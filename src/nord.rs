//! The user's NordVPN account: fetches the tunnel key and servers from NordVPN's API with the
//! curl that is part of Windows. The access token is used once and never stored. The key is
//! encrypted by Windows, so only this Windows account can read it.

use crate::vpn::Server;
use base64::{prelude::BASE64_STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{io::Write, os::windows::process::CommandExt, process::{Command, Stdio}};
use windows::Win32::{Foundation::{LocalFree, HLOCAL}, Security::Cryptography::*};
use windows::core::w;

const API: &str = "https://api.nordvpn.com/v1";
const PORT: u16 = 51820;
/// Where the user makes an access token.
pub const ACCOUNT: &str = "https://my.nordaccount.com/dashboard/nordvpn/";

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Account {
    /// The tunnel key, encrypted by Windows.
    key: String,
    pub on: bool,
    /// `None` means the fastest server anywhere.
    pub country: Option<u32>,
    pub countries: Vec<(u32, String)>,
    /// The servers last recommended for this country: (name, address, key).
    servers: Vec<(String, String, String)>,
}

impl Account {
    pub fn key(&self) -> Option<[u8; 32]> {
        unprotect(&BASE64_STANDARD.decode(&self.key).ok()?)?.try_into().ok()
    }
    pub fn servers(&self) -> Vec<Server> {
        self.servers.iter().filter_map(|(name, address, key)| Some(Server {
            name: name.clone(), address: address.parse().ok()?, key: BASE64_STANDARD.decode(key).ok()?.try_into().ok()?,
        })).collect()
    }
    pub fn remember(&mut self, servers: &[Server]) {
        self.servers = servers.iter().map(|s| (s.name.clone(), s.address.to_string(), BASE64_STANDARD.encode(s.key))).collect();
    }
    pub fn choose(&mut self, country: Option<u32>) {
        self.country = country;
        self.servers.clear();
    }
}

/// Asks NordVPN for the account's key and the lists. Takes a few seconds.
pub fn link(token: &str) -> Result<Account, String> {
    let token = token.trim();
    if token.len() < 20 || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("That doesn't look like an access token. It is a long code of letters and digits.".into());
    }
    let reply = get("/users/services/credentials", Some(token)).map_err(|code| match code {
        Some(22) => "NordVPN didn't accept the token. It may have expired, or been copied incompletely.".to_string(),
        _ => OFFLINE.into(),
    })?;
    let key: [u8; 32] = reply["nordlynx_private_key"].as_str().and_then(|k| BASE64_STANDARD.decode(k).ok()).and_then(|k| k.try_into().ok())
        .ok_or("NordVPN accepted the token but sent no key. Check that your subscription is active.")?;
    let mut account = Account {
        key: protect(&key).map(|k| BASE64_STANDARD.encode(k)).ok_or("Windows could not encrypt the key.")?,
        on: true,
        countries: countries(&get("/servers/countries", None).map_err(|_| OFFLINE)?),
        ..Default::default()
    };
    account.remember(&servers(None)?);
    Ok(account)
}

const OFFLINE: &str = "NordVPN could not be reached. Check your internet connection and try again.";

pub fn servers(country: Option<u32>) -> Result<Vec<Server>, String> {
    let only = country.map(|c| format!("&filters[country_id]={c}")).unwrap_or_default();
    let list = get(&format!("/servers/recommendations?filters[servers_technologies][identifier]=wireguard_udp{only}&limit=5"), None).map_err(|_| OFFLINE)?;
    let found = parse_servers(&list);
    if found.is_empty() { Err("NordVPN has no server there right now.".into()) } else { Ok(found) }
}

fn parse_servers(list: &Value) -> Vec<Server> {
    list.as_array().into_iter().flatten().filter_map(|s| {
        let tech = s["technologies"].as_array()?.iter().find(|t| t["identifier"] == "wireguard_udp")?;
        let key = tech["metadata"].as_array()?.iter().find(|m| m["name"] == "public_key")?["value"].as_str()?;
        Some(Server {
            name: s["name"].as_str()?.into(),
            address: std::net::SocketAddrV4::new(s["station"].as_str()?.parse().ok()?, PORT),
            key: BASE64_STANDARD.decode(key).ok()?.try_into().ok()?,
        })
    }).collect()
}

fn countries(list: &Value) -> Vec<(u32, String)> {
    let mut all: Vec<_> = list.as_array().into_iter().flatten()
        .filter_map(|c| Some((c["id"].as_u64()? as u32, c["name"].as_str()?.to_string()))).collect();
    all.sort_by(|a, b| a.1.cmp(&b.1));
    all
}

/// The error is curl's exit code.
fn get(path: &str, token: Option<&str>) -> Result<Value, Option<i32>> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(crate::shields::curl())
        // The options are piped in: other programs can read a command line, which would show the token.
        .args(["-q", "--globoff", "--fail", "--silent", "--proto", "=https", "--max-time", "20", "--config", "-"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW).spawn().map_err(|_| None)?;
    let mut options = format!("url = \"{API}{path}\"\n");
    if let Some(t) = token {
        options += &format!("user = \"token:{t}\"\n");
    }
    // Dropped at once, which tells curl that this is all.
    child.stdin.take().ok_or(None)?.write_all(options.as_bytes()).map_err(|_| None)?;
    let out = child.wait_with_output().map_err(|_| None)?;
    if !out.status.success() {
        return Err(out.status.code());
    }
    serde_json::from_slice(&out.stdout).map_err(|_| None)
}

pub(crate) fn protect(data: &[u8]) -> Option<Vec<u8>> {
    crypt(data, |i, o| unsafe { CryptProtectData(i, w!("Ember"), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, o) })
}
pub(crate) fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    crypt(data, |i, o| unsafe { CryptUnprotectData(i, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, o) })
}
fn crypt(data: &[u8], run: impl FnOnce(&CRYPT_INTEGER_BLOB, &mut CRYPT_INTEGER_BLOB) -> windows::core::Result<()>) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut _ };
    let mut out = CRYPT_INTEGER_BLOB::default();
    run(&input, &mut out).ok()?;
    unsafe {
        let result = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out.pbData as _)));
        Some(result)
    }
}

#[cfg(test)]
pub fn made_up(key: [u8; 32], servers: &[Server]) -> Account {
    // No such country, so NordVPN's real servers never take the place of the given ones.
    let mut a = Account { key: BASE64_STANDARD.encode(protect(&key).unwrap()), on: true, country: Some(999_999), countries: vec![(999_999, "Testland".into())], ..Default::default() };
    a.remember(servers);
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_stored_encrypted() {
        let secret = [42u8; 32];
        let hidden = protect(&secret).unwrap();
        assert!(!hidden.windows(8).any(|w| w == [42; 8]));
        let account = Account { key: BASE64_STANDARD.encode(hidden), ..Default::default() };
        assert_eq!(account.key(), Some(secret));
        assert_eq!(Account { key: "AAAA".into(), ..Default::default() }.key(), None);
        assert!(link("too short").is_err() && link("aaaaaaaaaaaaaaaaaaaa\"\nurl=x").is_err());
    }

    #[test]
    fn reads_server_lists() {
        let key = BASE64_STANDARD.encode([5u8; 32]);
        let list: Value = serde_json::from_str(&format!(r#"[{{"name":"UK #1","station":"192.0.2.1","technologies":[{{"identifier":"openvpn_udp"}},
            {{"identifier":"wireguard_udp","metadata":[{{"name":"public_key","value":"{key}"}}]}}]}},{{"name":"broken","station":"x","technologies":[]}}]"#)).unwrap();
        let found = parse_servers(&list);
        assert_eq!(found, [Server { name: "UK #1".into(), address: "192.0.2.1:51820".parse().unwrap(), key: [5; 32] }]);
        let mut a = Account::default();
        a.remember(&found);
        assert_eq!(a.servers(), found);
        a.choose(Some(1));
        assert!(a.servers().is_empty());
        assert!(parse_servers(&Value::Null).is_empty() && countries(&Value::Null).is_empty());
    }

    /// Uses the internet: `cargo test -- --ignored`. Only asks for NordVPN's public lists.
    #[test]
    #[ignore]
    fn nordvpn_lists_are_as_expected() {
        let all = countries(&get("/servers/countries", None).unwrap());
        assert!(all.len() > 50);
        let sweden = all.iter().find(|c| c.1 == "Sweden").unwrap().0;
        assert!(servers(None).unwrap().len() >= 2);
        assert!(servers(Some(sweden)).unwrap().iter().all(|s| s.name.contains("Sweden")));
        assert_eq!(link("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").err().unwrap(),
            "NordVPN didn't accept the token. It may have expired, or been copied incompletely.");
    }
}
