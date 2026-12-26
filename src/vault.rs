//! Saved logins: kept in one file that Windows encrypts for this Windows account, filled in when
//! the user picks one, and offered for saving when the user signs in somewhere.
//!
//! A login belongs to one exact origin (scheme, host and port). Nothing here ever matches loosely.

#![allow(dead_code)]

use crate::{address, nord, store};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, path::Path};

const FILE: &str = "logins.dat";
/// What follows the app's secret key in a message from the page.
pub const NOTE: &str = "login ";
/// Longer than any real name or password. Keeps a page from handing over megabytes.
const LONGEST: usize = 1000;

/// Has no `Debug`, so a password can't end up in a message by accident.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Login {
    pub origin: String,
    pub user: String,
    pub pass: String,
    /// Seconds since 1970, 0 = never used here.
    pub used: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Contents {
    logins: Vec<Login>,
    /// Origins where the user doesn't want to be asked.
    never: BTreeSet<String>,
}

#[derive(Default)]
pub struct Vault {
    inside: Contents,
    changed: bool,
    /// The file could not be read, so it was set aside.
    pub damaged: bool,
    /// It could not even be set aside. Nothing is saved then, because that would replace it.
    stuck: bool,
}

#[derive(Debug, Default, PartialEq)]
pub struct Imported {
    pub added: usize,
    pub updated: usize,
    pub same: usize,
    /// Not for a web address, such as logins of phone apps, or without a password.
    pub skipped: usize,
}

#[derive(PartialEq)]
enum Change { Added, Updated, Used, Same }

impl Vault {
    pub fn load(dir: &Path) -> Vault {
        let file = dir.join(FILE);
        let Some(hidden) = store::read(&file) else { return Vault::default() };
        let inside = nord::unprotect(&hidden).and_then(|mut plain| {
            let inside = serde_json::from_slice(&plain).ok();
            wipe(&mut plain);
            inside
        });
        if let Some(inside) = inside {
            return Vault { inside, ..Default::default() };
        }
        // Keep it: it may only be unreadable for now, or for this Windows account.
        let kept = (1..100).map(|n| dir.join(if n == 1 { "logins.damaged.dat".into() } else { format!("logins.damaged{n}.dat") })).find(|p| !p.exists());
        Vault { damaged: true, stuck: kept.is_none_or(|p| fs::rename(&file, p).is_err()), ..Default::default() }
    }

    /// Returns whether everything is safely on disk.
    pub fn save(&mut self, dir: &Path) -> bool {
        if !self.changed {
            return true;
        }
        if self.stuck {
            return false;
        }
        let Ok(mut plain) = serde_json::to_vec(&self.inside) else { return false };
        let hidden = nord::protect(&plain);
        wipe(&mut plain);
        self.changed = !hidden.is_some_and(|h| store::write_atomic(&dir.join(FILE), &h).is_ok());
        !self.changed
    }

    pub fn all(&self) -> &[Login] {
        &self.inside.logins
    }
    pub fn is_empty(&self) -> bool {
        self.inside.logins.is_empty()
    }

    /// The logins for exactly this page's origin, most recently used first.
    pub fn for_page(&self, url: &str) -> Vec<Login> {
        let Some(origin) = site(url) else { return vec![] };
        let mut found: Vec<Login> = self.inside.logins.iter().filter(|l| l.origin == origin).cloned().collect();
        found.sort_by_key(|l| std::cmp::Reverse(l.used));
        found
    }

    /// Adds a login, or updates the one with the same origin and name. Returns whether anything changed.
    pub fn put(&mut self, l: Login) -> bool {
        self.set(l).is_some_and(|c| c != Change::Same)
    }

    /// `None` if it isn't a login for a website.
    fn set(&mut self, mut l: Login) -> Option<Change> {
        l.origin = site(&l.origin).filter(|_| !l.pass.is_empty())?;
        let change = match self.find(&l.origin, &l.user) {
            None => {
                self.inside.logins.push(l);
                Change::Added
            }
            Some(old) => {
                let change = if old.pass != l.pass { Change::Updated } else if old.used < l.used { Change::Used } else { Change::Same };
                old.used = old.used.max(l.used);
                old.pass = l.pass;
                change
            }
        };
        self.changed |= change != Change::Same;
        Some(change)
    }

    fn find(&mut self, origin: &str, user: &str) -> Option<&mut Login> {
        self.inside.logins.iter_mut().find(|l| l.origin == origin && l.user == user)
    }

    pub fn remove(&mut self, origin: &str, user: &str) {
        let Some(origin) = site(origin) else { return };
        let before = self.inside.logins.len();
        self.inside.logins.retain(|l| l.origin != origin || l.user != user);
        self.changed |= self.inside.logins.len() != before;
    }

    pub fn touch(&mut self, origin: &str, user: &str, now: u64) {
        let Some(l) = site(origin).and_then(|o| self.find(&o, user)) else { return };
        if l.used < now {
            l.used = now;
            self.changed = true;
        }
    }

    /// Whether the user said never to offer saving here.
    pub fn never(&self, origin: &str) -> bool {
        site(origin).is_some_and(|o| self.inside.never.contains(&o))
    }
    pub fn set_never(&mut self, origin: &str) {
        if let Some(o) = site(origin) {
            self.changed |= self.inside.never.insert(o);
        }
    }

    /// Reads the file that Chrome, Brave, Opera, Edge, Firefox or Bitwarden exports.
    /// On an error nothing at all was imported.
    pub fn import_csv(&mut self, bytes: &[u8]) -> Result<Imported, String> {
        const WRONG: &str = "This doesn't look like a file of exported passwords. It should be a CSV file with columns for the address, the user name and the password.";
        let text = std::str::from_utf8(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes))
            // Guessing the letters would import passwords that are subtly wrong.
            .map_err(|_| "This file isn't in the UTF-8 text format that browsers export. If another program saved it again, export it once more.")?;
        let mut rows = rows(text).ok_or("This file seems to be cut off: a quotation mark is never closed. Export it once more.")?.into_iter();
        let head: Vec<String> = rows.next().unwrap_or_default().iter().map(|h| h.trim().to_ascii_lowercase()).collect();
        let column = |names: &[&str]| names.iter().find_map(|n| head.iter().position(|h| h == n));
        let (url, user, pass) = (column(&["url", "login_uri", "website"]).ok_or(WRONG)?,
            column(&["username", "login_username"]).ok_or(WRONG)?, column(&["password", "login_password"]).ok_or(WRONG)?);
        let used = column(&["timelastused"]); // Firefox, in milliseconds
        // Bitwarden puts all addresses of a login in one field.
        let several = head[url] == "login_uri";
        let mut done = Imported::default();
        for row in rows {
            let at = |i: usize| row.get(i).map_or("", String::as_str);
            let addresses: Vec<&str> = if several { at(url).split(',').collect() } else { vec![at(url)] };
            for address in addresses {
                let login = Login {
                    origin: address.into(), user: at(user).trim().into(), pass: at(pass).into(),
                    used: used.and_then(|i| at(i).parse::<u64>().ok()).unwrap_or(0) / 1000,
                };
                match self.set(login) {
                    None => done.skipped += 1,
                    Some(Change::Added) => done.added += 1,
                    Some(Change::Updated) => done.updated += 1,
                    Some(Change::Used | Change::Same) => done.same += 1,
                }
            }
        }
        Ok(done)
    }
}

/// The origin of a web address, written exactly as the web engine writes `location.origin`.
/// `None` for anything unusual: a login that is never offered is better than one offered elsewhere.
fn site(url: &str) -> Option<String> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let usual = match scheme.as_str() { "https" => 443, "http" => 80, _ => return None };
    // Browsers read a backslash as a slash, so "https://evil.example\@bank.example" is evil.example.
    let authority = rest.split(['/', '\\', '?', '#']).next()?.rsplit('@').next()?;
    if !authority.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b)) {
        return None;
    }
    let host = address::host(&format!("{scheme}://{authority}"))?;
    let port = match authority.get(host.len()..)? {
        "" | ":" => usual,
        p => p.strip_prefix(':')?.parse::<u16>().ok()?,
    };
    Some(if port == usual { format!("{scheme}://{host}") } else { format!("{scheme}://{host}:{port}") })
}

/// Splits CSV into rows without the empty ones. `None` if a quotation mark is never closed.
fn rows(text: &str) -> Option<Vec<Vec<String>>> {
    let (mut all, mut row, mut field) = (vec![], vec![], String::new());
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.next_if_eq(&'"').is_some() => field.push('"'),
            '"' if quoted => quoted = false,
            _ if quoted => field.push(c),
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' | '\n' => {
                row.push(std::mem::take(&mut field));
                all.push(std::mem::take(&mut row));
            }
            _ => field.push(c),
        }
    }
    row.push(field);
    all.push(row);
    all.retain(|r| r.iter().any(|f| !f.is_empty()));
    (!quoted).then_some(all)
}

fn wipe(plain: &mut [u8]) {
    plain.fill(0);
    std::hint::black_box(plain); // or the compiler would leave the useless-looking work out
}

/// The name and password in what follows `NOTE`.
pub fn parse_note(json: &str) -> Option<(String, String)> {
    #[derive(Deserialize)]
    struct Note { u: String, p: String }
    let n: Note = serde_json::from_str(json).ok()?;
    (!n.p.is_empty() && n.p.len() <= LONGEST * 4 && n.u.len() <= LONGEST * 4).then(|| (n.u.trim().into(), n.p))
}

/// A JavaScript string that is also safe inside HTML.
fn js(s: &str) -> String {
    serde_json::Value::from(s).to_string().replace('<', "\\u003c").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

/// Fills in a login. To be run in the main frame, when the user picked it.
/// Its result is 2 if a password was filled in, 1 if only the name was, 0 if nothing was.
pub fn fill_script(l: &Login, expected_origin: &str) -> String {
    match site(&l.origin) {
        Some(origin) if site(expected_origin).as_ref() == Some(&origin) => format!("({FILL})({RULES},{},{},{})", js(&origin), js(&l.user), js(&l.pass)),
        _ => "0".into(),
    }
}

/// Reports a sign-in, so that saving it can be offered. Goes into the script that runs before the
/// page's own. `send` is the name of a function there that takes a string.
pub fn capture_script(send: &str) -> String {
    format!(";({CAPTURE})({RULES},{send},{},{LONGEST});", js(NOTE))
}

/// Words in a field's name, id and so on: codes and cards, which are never logins, and user names.
const RULES: &str = r#"{code:/cvc|cvv|\bcsc\b|\botp|otp\b|one.?time|card.?(num|sec|ver|code)|\bcc-|security.?code|verif\w*.?code|\b(2fa|mfa|totp)\b|captcha|\bsearch/i,name:/user|login|e-?mail|account|phone|mobile|ident|member/i}"#;

/// The page may have moved on to another website by the time this runs, so the origin comes first.
/// Pages can't replace `window.location`, and until it matches nothing is used that they could
/// replace. Strict, so that functions of the page that get called can't look at this one, which
/// holds the password.
const FILL: &str = r#"(rules,origin,user,pass)=>{'use strict';
if(window.location.origin!==origin||window.top!==window||window.origin!==origin)return 0;
const inputs=(root,out=[])=>{for(const e of root.querySelectorAll('*')){if(e instanceof HTMLInputElement)out.push(e);if(e.shadowRoot)inputs(e.shadowRoot,out)}return out},
hint=e=>['name','id','autocomplete','placeholder','aria-label'].map(a=>e.getAttribute(a)||'').join(' '),
auto=(e,w)=>(e.getAttribute('autocomplete')||'').toLowerCase().split(/\s+/).includes(w),
usable=e=>!e.disabled&&!e.readOnly&&e.getClientRects().length>0&&getComputedStyle(e).visibility==='visible'&&!rules.code.test(hint(e)),
score=e=>auto(e,'username')?4:auto(e,'email')||e.type==='email'?3:rules.name.test(hint(e))?2:0,
best=(list,rank)=>{let b=null,s=-99;for(const e of list){const n=rank(e);if(n>s){b=e;s=n}}return b},
set=(e,v)=>{Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,v);
for(const n of['input','change'])e.dispatchEvent(new Event(n,{bubbles:true,composed:true}))},
password=()=>best(inputs(document).filter(e=>e.type==='password'&&usable(e)),e=>(form&&e.form===form?4:0)+(auto(e,'current-password')?2:auto(e,'new-password')?-2:0));
let active=document.activeElement;while(active&&active.shadowRoot&&active.shadowRoot.activeElement)active=active.shadowRoot.activeElement;
const form=active instanceof HTMLInputElement||active instanceof HTMLButtonElement?active.form:null;
let field=password();
const all=inputs(document),text=e=>['text','email','tel'].includes(e.type)&&usable(e),
name=field?best(all.slice(0,all.indexOf(field)).filter(e=>text(e)&&e.form===field.form).reverse(),score)
:best(all.filter(e=>text(e)&&(score(e)>0||e===active)),e=>score(e)+(e===active?8:form&&e.form===form?4:0));
if(name&&user)set(name,user);
if(field&&!field.isConnected)field=password();
if(field){set(field,pass);return 2}
return name&&user?1:0}"#;

/// Runs before the page's scripts, and keeps its own copy of everything it uses later, because pages
/// can replace all of it. Strict, so that no function of the page can get at the caller of this
/// one's `send`, whose text contains the app's secret key. Lists have no prototype, for the same reason.
///
/// Password fields are remembered when something is typed in them: that is cheaper than searching
/// the page at every click, reaches into shadow roots, and still works while a password is shown.
/// Of several passwords the second is the new one: "new, repeat" or "old, new, repeat".
const CAPTURE: &str = r#"(rules,send,note,longest)=>{'use strict';if(window.top!==window)return;try{
const apply=Reflect.apply,text=JSON.stringify,exec=RegExp.prototype.exec,list=Object.create,activation=navigator.userActivation,
get=(C,k)=>{const g=Object.getOwnPropertyDescriptor(C.prototype,k).get;return o=>apply(g,o,[])},
call=(C,k)=>{const f=C.prototype[k];return(o,...a)=>apply(f,o,a)},
type=get(HTMLInputElement,'type'),value=get(HTMLInputElement,'value'),inputForm=get(HTMLInputElement,'form'),most=get(HTMLInputElement,'maxLength'),
buttonForm=get(HTMLButtonElement,'form'),elements=get(HTMLFormElement,'elements'),count=get(HTMLCollection,'length'),nodes=get(NodeList,'length'),
tag=get(Element,'tagName'),attr=call(Element,'getAttribute'),closest=call(Element,'closest'),rects=call(Element,'getClientRects'),rectCount=get(DOMRectList,'length'),
content=get(Node,'textContent'),connected=get(Node,'isConnected'),kindOf=get(Node,'nodeType'),rootOf=call(Node,'getRootNode'),
inPage=call(Document,'querySelectorAll'),inShadow=call(DocumentFragment,'querySelectorAll'),
path=call(Event,'composedPath'),key=get(KeyboardEvent,'key'),been=get(UserActivation,'hasBeenActive'),
has=(re,s)=>apply(exec,re,[s])!==null,
kind=e=>{try{return type(e)}catch{return''}},
hint=e=>(attr(e,'name')||'')+' '+(attr(e,'id')||'')+' '+(attr(e,'autocomplete')||'')+' '+(attr(e,'placeholder')||'')+' '+(attr(e,'aria-label')||''),
auto=e=>attr(e,'autocomplete')||'',
code=e=>has(rules.code,hint(e))||most(e)>0&&most(e)<5,
named=e=>{const k=kind(e);return k==='text'||k==='email'||k==='tel'},
score=e=>has(/\busername\b/i,auto(e))?4:has(/\bemail\b/i,auto(e))||kind(e)==='email'?3:has(rules.name,hint(e))?2:0,
sent=list(null);
let typed=list(null),many=0,last='',sends=0;
const known=e=>{for(let i=0;i<many;i++)if(typed[i]===e)return true;return false},
secret=e=>(kind(e)==='password'||known(e))&&value(e)!==''&&!code(e),
remember=e=>{if(known(e))return;const kept=list(null);let n=0;for(let i=many>7?1:0;i<many;i++)if(connected(typed[i]))kept[n++]=typed[i];kept[n++]=e;typed=kept;many=n},
report=(form,field)=>{
let all,n;
if(form){all=elements(form);n=count(all)}else{const root=rootOf(field);all=kindOf(root)===9?inPage(root,'input'):inShadow(root,'input');n=nodes(all)}
let first=null,second=null,fresh=null;
for(let i=0;i<n;i++){const e=all[i];if(kind(e)===''||inputForm(e)!==form||!secret(e))continue;
if(!first)first=e;else if(!second)second=e;if(!fresh&&has(/\bnew-password\b/i,auto(e)))fresh=e}
const chosen=fresh||second||first;if(!chosen)return false;
let name=null,top=-1;
for(let i=0;i<n&&all[i]!==first;i++){const e=all[i];if(!named(e)||known(e)||inputForm(e)!==form||value(e)===''||code(e))continue;
const s=score(e),seen=rectCount(rects(e))>0;if(!seen&&s<3)continue;const r=s+(seen?10:0);if(r>=top){top=r;name=e}}
const u=name?value(name):last,p=value(chosen);
if(p.length>longest||u.length>longest)return true;
const m=note+'{"u":'+text(u)+',"p":'+text(p)+'}';
if(!sent[m]&&sends<20){sent[m]=1;sends++;send(m)}
return true},
on=(name,f)=>addEventListener(name,e=>{try{f(e,path(e))}catch{}},{capture:true,passive:true});
on('input',(e,p)=>{const t=p[0];if(kind(t)==='password')remember(t);else if(named(t)&&!known(t)&&!code(t)&&score(t)>0)last=value(t)});
on('submit',(e,p)=>{if(e.isTrusted&&been(activation))report(p[0],null)});
on('keydown',(e,p)=>{const t=p[0];if(e.isTrusted&&key(e)==='Enter'&&(kind(t)==='password'||known(t)))report(inputForm(t),t)});
on('click',(e,p)=>{if(!e.isTrusted)return;
for(let i=0;i<p.length&&i<12&&kindOf(p[i])!==9;i++){const b=p[i];if(kindOf(b)!==1)continue;
const t=tag(b),k=kind(b),button=t==='BUTTON';
if(!button&&k!=='submit'&&k!=='button'&&k!=='image'&&t!=='A'&&attr(b,'role')!=='button')continue;
if(has(/show|hide|reveal|toggle|visib|\beye|close|cancel|forgot/i,hint(b)+' '+(attr(b,'title')||''))||has(/^\s*(show|hide|close|cancel|forgot|back)\b/i,content(b)))return;
const form=button?buttonForm(b):k?inputForm(b):closest(b,'form');
if(form){report(form,null);return}
for(let j=many-1;j>=0;j--){const f=typed[j];if(connected(f)&&secret(f)){report(inputForm(f),f);return}}
return}})
}catch{}}"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn login(origin: &str, user: &str, pass: &str, used: u64) -> Login {
        Login { origin: origin.into(), user: user.into(), pass: pass.into(), used }
    }
    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ember-vault-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn vault_survives_a_restart() {
        let dir = folder("roundtrip");
        let mut v = Vault::load(&dir);
        assert!(v.is_empty() && !v.damaged && v.save(&dir) && !dir.join(FILE).exists());
        assert!(v.put(login("https://a.test", "me", "made-up-secret", 5)));
        assert!(!v.put(login("https://a.test:443/", "me", "made-up-secret", 3)));
        v.set_never("https://b.test/page");
        assert!(v.save(&dir));
        let raw = fs::read(dir.join(FILE)).unwrap();
        for secret in ["made-up-secret", "a.test"] {
            assert!(!raw.windows(secret.len()).any(|w| w == secret.as_bytes()));
        }
        let mut again = Vault::load(&dir);
        assert!(again.all() == v.all() && again.never("https://b.test") && !again.never("https://a.test") && !again.damaged);
        // Nothing changed, so nothing is written.
        fs::remove_file(dir.join(FILE)).unwrap();
        again.touch("https://a.test", "me", 4);
        assert!(again.save(&dir) && !dir.join(FILE).exists());
        again.touch("https://a.test", "me", 9);
        assert!(again.save(&dir) && Vault::load(&dir).all()[0].used == 9);
        again.remove("https://a.test", "you");
        again.remove("http://a.test", "me");
        assert!(!again.is_empty());
        again.remove("https://a.test", "me");
        assert!(again.save(&dir) && Vault::load(&dir).is_empty());
        // A failed save is tried again.
        again.put(login("https://a.test", "me", "x", 0));
        assert!(!again.save(&dir.join("missing")) && again.save(&dir) && !Vault::load(&dir).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn vault_keeps_damaged_files() {
        let dir = folder("damaged");
        let foreign = nord::protect(b"{}").unwrap();
        for (n, bad) in [&b"not encrypted"[..], b"", &foreign].into_iter().enumerate() {
            fs::write(dir.join(FILE), bad).unwrap();
            let mut v = Vault::load(&dir);
            assert!(v.damaged && v.is_empty() && !dir.join(FILE).exists());
            let kept = dir.join(if n == 0 { "logins.damaged.dat".into() } else { format!("logins.damaged{}.dat", n + 1) });
            assert!(fs::read(&kept).unwrap() == bad);
            v.put(login("https://a.test", "me", "new", 0));
            assert!(v.save(&dir) && fs::read(&kept).unwrap() == bad && !Vault::load(&dir).damaged);
        }
        // With no free name left, the file stays where it is and is never replaced.
        for n in 4..100 {
            fs::write(dir.join(format!("logins.damaged{n}.dat")), "x").unwrap();
        }
        fs::write(dir.join(FILE), "bad").unwrap();
        let mut v = Vault::load(&dir);
        v.put(login("https://a.test", "me", "new", 0));
        assert!(v.damaged && !v.save(&dir) && fs::read(dir.join(FILE)).unwrap() == b"bad");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn vault_never_matches_another_site() {
        let mut v = Vault::default();
        v.put(login("https://a.com", "old", "1", 1));
        v.put(login("https://a.com", "new", "2", 2));
        let names = |v: &Vault, url: &str| v.for_page(url).into_iter().map(|l| l.user).collect::<Vec<_>>();
        for same in ["https://a.com", "https://a.com/x?y#z", "https://a.com:443/", "https://A.com/", "https://u:p@a.com/"] {
            assert_eq!(names(&v, same), ["new", "old"], "{same}");
        }
        for other in ["http://a.com", "https://a.com:8443", "https://a.com.evil.com", "https://sub.a.com", "https://xa.com", "https://a.co", "https://a.com.",
            "https://evil.com/https://a.com", "https://evil.com\\@a.com", "https://evil.com#@a.com", "https://evil.com?@a.com", "https://a.com@evil.com", "https://a.com:443@evil.com",
            "https://a.com:x", "https://a.com:99999", "https://a.com%2eevil.com", "https://\u{430}.com", "blob:https://a.com/1", "view-source:https://a.com", "about:blank", "data:,https://a.com",
            "file:///a.com", "android://x@a.com/", "ember:history", "a.com", "https://", "", "null"] {
            assert!(v.for_page(other).is_empty(), "{other}");
        }
        assert_eq!(site("HTTP://[::1]:080/x").as_deref(), Some("http://[::1]"));
        assert_eq!(site("http://localhost:3000").as_deref(), Some("http://localhost:3000"));
        assert!(!v.put(login("null", "x", "y", 0)) && !v.put(login("https://a.com", "x", "", 0)));
        v.set_never("null");
        assert!(!v.never("null"));
    }

    #[test]
    fn vault_imports_csv() {
        let mut v = Vault::default();
        v.put(login("https://a.test", "me", "same", 7));
        v.put(login("https://b.test", "me", "old", 0));
        let done = v.import_csv("\u{feff}name,url,username,password,note\r\n\
            a,https://a.test/login,me,same,\r\n\
            b,https://b.test/,me,\"n,e\"\"w\n2\",\"two\r\nlines\"\r\n\
            \r\n\
            c,https://c.test:8443/x,, sp\"ace ,\r\n\
            app,android://abc==@com.example.app/,me,pw,\r\n\
            empty,https://d.test/,me,,\r\n\
            short,https://e.test/\r\n\
            f,https://f.test,\u{fc}ser,p\u{e4}ss".as_bytes()).unwrap();
        assert_eq!(done, Imported { added: 2, updated: 1, same: 1, skipped: 3 });
        let pass = |url: &str| v.for_page(url).remove(0).pass;
        assert_eq!(pass("https://b.test"), "n,e\"w\n2");
        assert_eq!(pass("https://c.test:8443"), " sp\"ace ");
        assert_eq!(pass("https://f.test"), "p\u{e4}ss");
        assert_eq!(v.for_page("https://a.test")[0].used, 7);

        let one = |text: &str| { let mut v = Vault::default(); v.import_csv(text.as_bytes()).map(|d| (d, v)).map_err(|_| ()) };
        // Firefox, with its columns in another order than Chrome's.
        let (_, v) = one("\"url\",\"username\",\"password\",\"httpRealm\",\"timeLastUsed\"\n\"https://a.test\",\"u\",\"p\",,\"1700000000123\"").ok().unwrap();
        assert!(v.all() == [login("https://a.test", "u", "p", 1_700_000_000)]);
        let (d, v) = one("folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\n\
            ,,login,x,,,0,\"https://a.test,https://b.test/x\",u,p,\n,,note,x,text,,0,,,,").ok().unwrap();
        assert!(d.added == 2 && d.skipped == 1 && !v.for_page("https://b.test").is_empty());
        assert_eq!(one("url,username,password").ok().unwrap().0, Imported::default());
        for bad in ["", "hello", "url,username\nhttps://a.test,u", "url,username,password\nhttps://a.test,u,p\nhttps://b.test,u,\"p"] {
            assert!(one(bad).is_err(), "{bad}");
        }
        assert!(Vault::default().import_csv(b"url,username,password\nhttps://a.test,u,\xff").is_err());
    }

    #[test]
    fn vault_scripts_are_escaped() {
        let nasty = "\"'`\\</script><!--\u{2028}\u{2029}\n${x}{}";
        let l = login("https://a.test", nasty, nasty, 0);
        let script = fill_script(&l, "https://a.test/page");
        let args = &script[FILL.len() + RULES.len()..];
        assert!(!args.contains('<') && !args.contains(['\u{2028}', '\u{2029}', '\n']));
        let read: Vec<String> = serde_json::from_str(&format!("[{}]", args.split_once("\"https").map(|(_, r)| format!("\"https{}", r.strip_suffix(')').unwrap())).unwrap())).unwrap();
        assert!(read == ["https://a.test", nasty, nasty]);
        for other in ["http://a.test", "https://a.test:444", "https://b.test", "null", ""] {
            assert_eq!(fill_script(&l, other), "0");
        }
        // web.rs puts the app's key where it finds this word.
        assert!(!capture_script("s").contains("KEY") && capture_script("s").contains("},s,\"login \",1000);"));
    }

    #[test]
    fn vault_reads_notes() {
        assert!(parse_note(r#"{"u":" me ","p":" p\"w "}"#) == Some(("me".into(), " p\"w ".into())));
        for bad in ["", "{}", "null", r#"{"u":"me"}"#, r#"{"u":"me","p":""}"#, r#"{"u":1,"p":"x"}"#, r#"{"u":"a","p":"b"} x"#] {
            assert!(parse_note(bad).is_none(), "{bad}");
        }
        assert!(parse_note(&format!(r#"{{"u":"","p":"{}"}}"#, "x".repeat(5000))).is_none());
    }
}
