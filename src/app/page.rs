//! What Drakonyx says about the page in front: its connection, that it stopped working, or that it is broken.

use super::*;
use serde_json::{json, Value};
use webview2_com::DevToolsProtocolEventReceivedEventHandler;

pub const STOPPED: &str = "This page stopped working";
const NEW_ISSUE: &str = "https://github.com/AkiraStryx/drakonyx/issues/new";

/// Who a certificate is for and who issued it, until when it holds (seconds since 1970), and what is wrong with it.
#[derive(Debug, PartialEq)]
pub struct Certificate { to: String, by: String, until: i64, wrong: Option<&'static str>, partly: bool }

/// Reads the engine's report about the security of a page. None if it has no certificate.
fn certificate(report: &Value) -> Option<Certificate> {
    let state = &report["visibleSecurityState"];
    let c = state["certificateSecurityState"].as_object()?;
    // Whoever made the certificate chose these, so they stay on one line.
    let name = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").replace(|c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'), " ").trim().chars().take(100).collect::<String>();
    let wrong = c.get("certificateNetworkError").and_then(Value::as_str).filter(|e| !e.is_empty()).map(|e| match e {
        _ if e.contains("DATE_INVALID") => "It has expired, or isn't valid yet.",
        _ if e.contains("COMMON_NAME_INVALID") => "It belongs to another site.",
        _ if e.contains("AUTHORITY_INVALID") => "Windows doesn't trust whoever issued it.",
        _ if e.contains("REVOKED") => "It was withdrawn.",
        _ => "The web engine doesn't accept it.",
    });
    let secure = state["securityState"] == "secure";
    Some(Certificate { to: name("subjectName"), by: name("issuer"), until: c.get("validTo").and_then(Value::as_f64).unwrap_or(0.0) as i64, wrong, partly: wrong.is_none() && !secure })
}

/// The message about a connection. `offset` is the local time zone in seconds.
fn describe(host: &str, c: &Certificate, offset: i64) -> String {
    let or = |s: &str| if s.is_empty() { "not stated".to_string() } else { s.to_string() };
    let summary = match c.wrong {
        Some(why) => format!("Be careful: the certificate of this site is not valid. {why} Someone could be pretending to be {host}."),
        None if c.partly => "The certificate is valid, but the web engine doesn't count this page as fully secure. Parts of it may have come without encryption.".into(),
        None => format!("The connection is encrypted, and the certificate is valid. You are connected to {host}. That doesn't say whether the site itself is honest."),
    };
    let until = if c.until <= 0 { or("") } else { history::day_and_time(c.until as u64, 0, offset).0 }; // as from 1970, so never "Today"
    format!("{host}\n\n{summary}\n\nCertificate for: {}\nIssued by: {}\nValid until: {until}", or(&c.to), or(&c.by))
}

/// What a report about a broken site holds: (name, value).
fn report(host: &str, engine: &str, shield: bool) -> [(&'static str, String); 4] {
    [("Website", host.into()), ("Drakonyx", env!("CARGO_PKG_VERSION").into()), ("WebView2", engine.into()), ("Ad and tracker blocking on this site", if shield { "on" } else { "off" }.into())]
}

fn lines(report: &[(&str, String)]) -> String {
    report.iter().map(|(name, value)| format!("{name}: {value}")).collect::<Vec<_>>().join("\n")
}

/// The page on GitHub where the report can be read, added to and submitted.
fn issue_url(report: &[(&str, String)]) -> String {
    let body = format!("{}\n\nWhat goes wrong:\n", lines(report));
    format!("{NEW_ISSUE}?title={}&body={}", address::encode(&format!("Broken site: {}", report[0].1)), address::encode(&body))
}

impl App {
    /// Asks the engine about the connection of the active page. `Ev::Certificate` answers.
    pub(super) fn ask_certificate(&self) {
        const REPORT: PCWSTR = w!("Security.visibleSecurityStateChanged");
        let t = &self.tabs[self.active];
        let Some(l) = t.live() else { return };
        let (id, url, view) = (t.id, l.source(), l.view.clone());
        // It reports once as soon as it is asked to, and is stopped again right after.
        let seen = Rc::new(RefCell::new(None));
        let mut token = 0i64;
        let receiver = unsafe { view.GetDevToolsProtocolEventReceiver(REPORT) }.and_then(|r| unsafe {
            let seen = seen.clone();
            r.add_DevToolsProtocolEventReceived(&DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                let json = args.map(|a| web::string(|p| a.ParameterObjectAsJson(p))).unwrap_or_default();
                *seen.borrow_mut() = serde_json::from_str::<Value>(&json).ok();
                Ok(())
            })), &mut token)?;
            Ok(r)
        }).ok();
        tools::ask(&l.view, "Security.enable", json!({}), move |_| {
            let (seen, url, receiver) = (seen.clone(), url.clone(), receiver.clone());
            tools::ask(&view, "Security.disable", json!({}), move |_| {
                if let Some(r) = &receiver {
                    unsafe { let _ = r.remove_DevToolsProtocolEventReceived(token); }
                }
                post(Ev::Certificate { id, url: url.clone(), found: seen.borrow().as_ref().and_then(certificate) });
            });
        });
    }

    pub(super) fn show_certificate(&self, id: u32, url: &str, found: Option<Certificate>) {
        let same = self.tabs[self.active].id == id && self.tabs[self.active].live().is_some_and(|l| address::origin(&l.source()) == address::origin(url));
        let Some(host) = address::host(url).filter(|_| same) else { return };
        alert(&match found {
            _ if url.starts_with("http://") => format!("{host}\n\nThis connection is not encrypted, so there is no certificate.{}",
                if security::insecure(url) { " Others on the network could read or change what you see and send." } else { "" }),
            Some(c) => describe(&host, &c, time_zone()),
            None => format!("{host}\n\nThe web engine has no certificate for this page. The page may not have finished loading, or didn't come from the site itself."),
        });
    }

    /// The site of the active tab, if a report about it could help others. Never for private tabs.
    pub(super) fn reportable(&self) -> Option<String> {
        let t = &self.tabs[self.active];
        address::host(&t.url).filter(|h| !t.private && !security::local(h))
    }

    pub(super) fn report_site(&mut self) {
        let Some(host) = self.reportable() else { return };
        let engine = self.env.as_ref().map(|e| web::string(|p| unsafe { e.BrowserVersionString(p) })).filter(|v| !v.is_empty()).unwrap_or("not known".into());
        let report = report(&host, &engine, self.shields.enabled_for(&self.tabs[self.active].url));
        let text = format!("This opens a new tab on GitHub with a report for the makers of Drakonyx. Only this is filled in:\n\n{}\n\n\
            GitHub gets these details when the tab opens. The report is only made if you submit it there, for which you need a GitHub account. \
            It will then be public: anyone can read it, so don't add anything private.\n\nOpen it?", lines(&report));
        if dialog::confirm(self.hwnd, "Report a broken site", &text) {
            let at = self.add_tab(issue_url(&report), "Report a broken site".into(), false);
            self.activate(at);
        }
    }

    /// Pages went away under the user: leaves their full screen, and lets the keys reach Drakonyx.
    pub(super) fn after_crash(&mut self, gone: &[u32]) {
        let active = self.tabs[self.active].id;
        if self.restore_to.is_some() && gone.contains(&self.full.unwrap_or(active)) {
            self.set_fullscreen(false);
        }
        if gone.contains(&active) && !self.editing() && !self.minimized {
            unsafe { let _ = SetFocus(Some(self.hwnd)); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(security: &str, error: Option<&str>) -> Value {
        let mut c = json!({ "subjectName": "a.test", "issuer": "Made-up\nRoot", "validTo": 1_800_029_199, "certificate": ["MII"] });
        if let Some(e) = error {
            c["certificateNetworkError"] = e.into();
        }
        json!({ "visibleSecurityState": { "securityState": security, "certificateSecurityState": c } })
    }

    #[test]
    fn certificates_are_explained() {
        let text = |security, error| describe("a.test", &certificate(&state(security, error)).unwrap(), 0);
        let good = text("secure", None);
        assert!(good.contains("certificate is valid") && good.ends_with("Certificate for: a.test\nIssued by: Made-up Root\nValid until: Friday 15 January 2027"), "{good}");
        let bad = text("insecure-broken", Some("net::ERR_CERT_DATE_INVALID"));
        assert!(bad.contains("not valid. It has expired") && !bad.contains("is valid"), "{bad}");
        assert!(text("insecure-broken", Some("net::ERR_CERT_NEW_KIND")).contains("not valid. The web engine"));
        assert!(text("insecure", None).contains("fully secure"));
        assert_eq!(certificate(&json!({ "visibleSecurityState": { "securityState": "neutral" } })), None);
        assert_eq!(certificate(&Value::Null), None);
    }

    #[test]
    fn reports_hold_nothing_else() {
        let r = report("shop.test", "149.0.1", false);
        assert_eq!(lines(&r), format!("Website: shop.test\nDrakonyx: {}\nWebView2: 149.0.1\nAd and tracker blocking on this site: off", env!("CARGO_PKG_VERSION")));
        assert_eq!(issue_url(&r), format!("https://github.com/AkiraStryx/drakonyx/issues/new?title=Broken+site%3A+shop.test&body=Website%3A+shop.test%0ADrakonyx%3A+{}\
            %0AWebView2%3A+149.0.1%0AAd+and+tracker+blocking+on+this+site%3A+off%0A%0AWhat+goes+wrong%3A%0A", env!("CARGO_PKG_VERSION")));
    }
}
