# Drakonyx

A small web browser for Windows, written in Rust, with built-in ad and tracker blocking.

![A new tab in Drakonyx](new-tab-preview.png)

- **Interface, tabs and blocking:** Rust and native Win32. The toolbar and new-tab page use no web engine.
- **Ad blocking:** the open-source `adblock` engine ([credits](THIRD-PARTY.txt)), with EasyList, EasyPrivacy, uBlock and further lists. Drakonyx looks hourly whether one is due: most after 4 days, uBlock's quick fixes after 8 hours. They come from easylist.to and GitHub.
- **Web pages:** Microsoft WebView2 (Chromium), which is part of Windows 11 and updated automatically by Microsoft.

## Install

Download [`DrakonyxSetup.msi`](https://github.com/AkiraStryx/drakonyx/releases/latest) and open it. It installs for your Windows account only, without administrator rights, and adds Drakonyx to the Start menu.

- **Default browser:** choose it when the installer finishes, or later with "Default browser…" in the menu. Windows only lets you make the change yourself, so this opens the right page of Settings.
- **Update:** see [Updates](#updates), or open a newer `DrakonyxSetup.msi`. Your tabs come back afterwards, but private tabs are closed. Close any open Drakonyx message first.
- **Remove:** Settings > Apps > Installed apps. It asks whether to keep your bookmarks, history, passwords and sign-ins.

The files are not code-signed, so Windows may warn about an unknown publisher.

## Updates

Drakonyx looks for a newer version at most every 6 hours and downloads it in the background. Choose **Update now** in Settings > Updates, or let it install when you next start Drakonyx. "Update by itself" switches the second part off.

- A download is only installed if it is signed with the maker's key, is newer, and matches the signed size and checksum. It is checked again right before installing.
- With the VPN on, updates are downloaded through it. After two failed attempts Drakonyx stops trying by itself.
- Updates come from this project's [releases](https://github.com/AkiraStryx/drakonyx/releases). If you build your own Drakonyx, put your own address in `ADDRESS` in `src/update.rs` and your own key in `assets/update.pub`; `tools/make-release.ps1` explains both.

Until version 0.12 Drakonyx was called Ember. If you had it, everything you kept stays in `%LOCALAPPDATA%\Ember` and is used from there.

## Settings

"Settings" at the bottom of the menu opens a page with every setting, grouped and searchable. `drakonyx:settings` or `chrome://settings` in the address bar opens it too.

The very first time, unless a link starts it, Drakonyx opens with a welcome page (`drakonyx:welcome`) that offers the most useful of them. Settings > About Drakonyx shows it again.

## How it saves memory and CPU

- A background tab is suspended after 30 seconds, which stops its CPU use, and unloaded after 5 minutes, which frees its memory. Change the time under "Free memory from idle tabs" in the menu.
- An unloaded tab reloads when you click it, at the same scroll position and with its Back and Forward history.
- Emptying a tab doesn't sign you out: Drakonyx keeps the site's session cookies and what it stored for that tab, and puts both back. If tabs are reopened at the next start, both are kept until then in `signin.dat` and `signin-tabs.dat`, encrypted by Windows for your account. They are never kept for private tabs, and clearing browsing data deletes them.
- While the window is minimised, the front tab is suspended too, and all of it goes sooner: pages after 10 seconds, and the memory of background tabs after a minute.
- The animated logo on new tabs is drawn without the web engine. It moves only while Drakonyx is the program in use, and rests after 30 seconds without a key or the mouse. It stays still if Windows' "Animation effects" setting is off.
- Tabs that are playing sound, sending a file or downloading are left alone, and for 10 minutes so are sign-in pages that may wait for an approval on your phone. A tab you muted may sleep, unless it can be a call. Tabs you have typed in, and private tabs, are never unloaded.
- Restored tabs load only when you open them. Blank tabs use no engine at all.
- If a page stops working, its tab stays and has a Reload button. Drakonyx doesn't load it again by itself.
- Tabs on the same site share a process.

## History, suggestions and bookmarks

- **History** (Ctrl+H) keeps the last 90 days, up to 5,000 pages, one entry per address. Older ones are removed when Drakonyx starts. Ctrl+Shift+Del clears it along with cookies and site data. If no ordinary page is open, cookies and site data are deleted the next time one opens.
- **Private tabs** aren't added to history, reopened tabs or the saved session, and their cookies go when the last private tab closes. Downloads and bookmarks you make stay. Websites, your search engine, your network and Microsoft SmartScreen can still see what you open.
- **Address suggestions** come only from your history and bookmarks. Nothing you type is sent anywhere until you press Enter. Then, anything that isn't an address goes to your search engine: DuckDuckGo unless you change it under "Search with".
- **Bookmarks** (Ctrl+Shift+O) are grouped by folder.
- **The bookmarks bar** shows bookmarks and folders under the address bar, and what doesn't fit is behind ». Ctrl+Shift+B hides or shows it. It takes no space while you have no bookmarks. Middle-click opens in a new tab. Drag entries to reorder them, or drop a bookmark on a folder to put it inside. Right-click, on the bar or on the bookmarks page, to rename, move or remove. A folder exists as long as something is in it. Site icons come from the other browser when you import bookmarks, or from a site when you visit it in a normal tab; Drakonyx never contacts a site just to get its icon. They are kept in `icons.json`, for bookmarks only.
- **Import** in the menu brings over bookmarks from Chrome, Edge, Opera and most other browsers built on Chromium, with their folders, and history (the last 90 days, up to 5,000 pages). The other browser can usually stay open, its data is only read, and importing again adds only what is new.

## Tabs, workspaces and split view

- **Pin a tab** by right-clicking it. Pinned tabs are small, stay at the left and come back when Drakonyx starts, even if other tabs don't.
- **Right-click a tab** to put it in a group, move it to a workspace, mute or duplicate it, or show it next to the active one. A group has a name and a colour; click its name to fold it away, or right-click it to open a new tab in it or move it to another workspace.
- **Drag a tab** to put it somewhere else: in or out of a group, or among the pinned tabs. Hold it over another tab for half a second to make a group of the two. Drag a group by its name to move all of it. Esc cancels.
- **Workspaces** are separate sets of tabs. Make one under "Tabs > Workspaces" in the menu; a button for switching then appears.
- **Search tabs** (Ctrl+Shift+A) finds open tabs in every workspace and those you closed since Drakonyx started.
- **Tabs on the left** is in the same menu.

## Extensions

Open an extension's page in the [Chrome Web Store](https://chromewebstore.google.com) or in [Opera add-ons](https://addons.opera.com) and press **Add to Drakonyx** in the toolbar. Drakonyx downloads it, checks its signature and shows what it may do before anything is added. The puzzle button has the menu of all extensions: switch them off, unpin them, open their options or remove them. **Settings > Extensions** has the same.

- **Updates:** Drakonyx looks once a day. A new version that wants to do more than before waits for your answer.
- **Side panels** open beside the page: from the extension's button if its maker chose that, or with "Open side panel" in its menu.
- **Signing in** for an extension happens in a tab, so you see which website asks. The tab closes when you're done, and only that extension gets the answer. Closing the tab yourself cancels it.
- **Not in private tabs:** extensions get nothing there, and nothing of the files on your PC.
- **With the VPN on,** extensions that choose their own way to the internet are off.
- **What no extension gets:** the developer tools' control over pages, managing other extensions, saving whole pages and the privacy settings. History and bookmarks pages of their own, Drakonyx's bookmarks and signing in with the browser's own Google account don't work either. Drakonyx says so before you add one that asks for them.
- **New tab pages:** Drakonyx asks whether to use one that an extension brings, and keeps its own otherwise. Change it in the extension's menu or under **Settings > Appearance**. Private tabs always have Drakonyx's.
- **Opera's files** are signed by their maker only, not by the store as well.

An extension that may change all websites can see everything you do there, passwords included. Add only those whose makers you trust.

## Page tools

Under "Page" in the menu: reading view (F9), pop-out video, screenshots of what you see (Ctrl+Shift+S) or the whole page, and dark pages. Screenshots are copied and saved in `Pictures\Drakonyx screenshots`. Pop-out doesn't reach videos in frames from other sites, and not every page has an article for the reading view.

## Downloads

Drakonyx asks where to save each file before it downloads it, and starts in the folder you used last. In Settings > Downloads you can switch the question off and choose the folder that files go to by themselves.

A small message at the top right shows how a download is doing, and Ctrl+J lists all since Drakonyx started. A download can be paused and continued there. By keyboard, Ctrl+J goes to the list, Tab and the arrow keys choose, Enter presses and Esc goes back to the page. A program that can't be verified says **Unverified download**, with **Keep** and **Remove**. Keep has this PC's virus scanner check the file first, and it stays marked as from the internet, so Windows can check it again when you open it. Without an answer it is deleted when Drakonyx closes. Only a program that Microsoft SmartScreen has checked, and doesn't know as dangerous, can be kept. One that it knows says **Blocked: may be dangerous** and is deleted, and so is a file in which a virus was found. If SmartScreen can't be reached, the web engine may let a download through unchecked; Windows can still check it when you open it.

## Look, sound and limits

- **Look and sound:** nine themes or a colour of your own, a sidebar for chat, video and music sites (Ctrl+Shift+E), speed dial on new tabs, and key and tab sounds. Everything but speed dial is off until you turn it on. Sidebar sites are ordinary websites: they use memory while open, and sign-ins are shared with your tabs.
- **Memory limit:** when web pages use more, Drakonyx unloads the idle tab you left longest ago. It never unloads what you see, private tabs, or tabs that play, download or hold text you typed, so use can go over the limit.
- **When Windows runs low on memory,** Drakonyx unloads idle tabs in the same way, two at a time, until there is enough again. This is always on.
- **CPU and network limits** hold for all web pages together. Turning the network limit on for the first time reloads the open pages.

## Passwords

- Drakonyx offers to save a password when you sign in, never in private tabs or for sites without a secure connection. The key button in the address bar fills it in. It is only offered on exactly the site it belongs to, and never filled in without your click.
- **Import** takes the CSV file that other browsers can export. That file can be read by anyone who opens it, so Drakonyx offers to delete it afterwards.
- Passwords are in `logins.dat`, encrypted by Windows for your account. Another program running as you could still decrypt them, as with other browsers. There is no sync and no master password, and the file can't be read on another PC, so don't let it be your only copy.
- A copied password leaves the clipboard after a minute and is kept out of Windows' clipboard history.

## Security

- **Block lists** adds lists for cookie notices, annoyances, malware and other languages, any list by its address, or your own rules. They block parts of pages, and a page that is on a list itself is replaced by a warning, which you can click through. SmartScreen also checks for bad sites. Not everything is caught: connections of the WebSocket kind, "sponsored" articles, and trackers disguised as part of the site can get through.
- **Hide this PC from fingerprinting** gives sites slightly changed answers about graphics, sound and hardware. It makes tracking harder, not impossible, and background scripts of a page still see the real values. Turning the shield off for a site turns it off there.
- **Videos that start by themselves** can be allowed, allowed only without sound, or stopped until you click play. The shield menu leaves a site out. It doesn't cover sound that a page computes itself, as some games do.
- **Tracking protection by the web engine** works next to Drakonyx's own blocker. Strict stops more, but some sites and sign-ins may stop working.
- **Clear browsing data on exit** deletes cookies, site data, cached files and history. Bookmarks, passwords and open tabs stay.

- **Secure connections:** an `http://` address is opened with HTTPS instead. If the site doesn't offer it, Drakonyx asks before opening it, and a warning sign shows in the address bar. Agreeing to that lasts until you close Drakonyx. Devices on the home network are left alone. Addresses with their own port number (`http://site.com:8080`) and forms sent to an `http://` address are not switched, and only the warning sign tells you. Switch it off under "Security" in the menu.
- **Site permissions** lists what each site was allowed or refused. Click a row to change the answer, or ✕ to be asked again. Camera, microphone, location, notifications and the clipboard can be refused on every site under "Security", which also takes back what sites were allowed before.
- **Pop-ups** you ask for, such as sign-in windows, open as tabs, so blocking, HTTPS and the VPN cover them too. One click opens one window. Others are stopped, and a button in the address bar lists them, opens one, or allows the site. Windows that show ads are stopped even if you clicked.
- **Drakonyx Shield** in the address bar shows what was blocked and switches blocking for this site or everywhere.
- **Links** lose codes that only identify who clicked, such as `fbclid` and `gclid`, unless a site adds them while redirecting you. Sites are also sent the Global Privacy Control signal, though not always with the first request of a link that opens in a new tab. Turning the shield off for a site leaves its links as they are.
- **Connection and certificate** in the shield menu shows who a site's certificate is for, who issued it and until when it is valid.
- **Report a broken site** under Help in the menu opens a filled-in report on GitHub. It holds the site's name, the versions of Drakonyx and WebView2, and whether blocking is on. Drakonyx shows this first, and nothing is published until you submit it there. It isn't offered in private tabs.
- **Skip tracking detours:** a link that goes by way of a known tracker (such as `l.facebook.com`, `out.reddit.com` or `google.com/url`), or to Google's or Bing's copy of a page (AMP), opens the real page straight away. It goes through the same checks as any other page. Links for signing in, sent forms and addresses on your own network are left alone, and so is everything from a site where the shield is off. If a site only redirects to a tracker, the tracker can still see one request. Links from cashback sites may need this to be off.
- **Forget a site when you close it:** switch it on for a site in the menu of the shield. When its last tab closes, or Drakonyx does, its cookies, stored data and history are deleted, for every address that ends in that name. On shared hosts such as `github.io` each site counts by itself. A tab that went on to another site still counts, because you may come back. Pictures and other files the engine keeps to load pages faster are not kept by site, so they stay until you clear browsing data.
- Microsoft SmartScreen, site isolation and certificate checks are the web engine's own and stay on. SmartScreen sends information about sites and downloads to Microsoft to check them. WebView2 may also send Microsoft diagnostic data, but Drakonyx keeps its crash reports on this PC; Windows Settings > Privacy & security > Diagnostics & feedback controls the optional part. See [Microsoft's privacy statement](https://aka.ms/privacy).

- **Notifications:** a site can ask to show them only after you click something on it.

## NordVPN

Under "NordVPN" in the menu, paste an access token from your Nord Account. Drakonyx then sends its own traffic, and no other program's, through an encrypted WireGuard (NordLynx) tunnel. The VPN button switches it and picks the country.

- **If the tunnel drops, pages stop loading.** They never fall back to the normal connection while the VPN is on. Names are looked up through NordVPN too, and video calls can't use another route.
- **Not in the tunnel:** devices on the home network, opened by number (`192.168.1.1`), by a name without a dot, or by one ending in `.local`; this PC itself (`localhost`); and Drakonyx's own requests to NordVPN, for linking your account and fetching server lists. Updates of WebView2 are done by Microsoft's updater, outside Drakonyx. Drakonyx switches off the engine's own Microsoft account lookup, which ignored the tunnel, and its crash reports to Microsoft, which might have. Other background traffic of Microsoft's engine or of Windows, such as the check for dangerous sites or passkeys, could still go outside it. We haven't seen that happen.
- **The token is used once and not stored.** The key it fetches is encrypted by Windows for your account. Unlinking removes it from this PC but doesn't cancel the token; do that in your Nord Account.
- The tunnel has no IPv6, like NordVPN itself, and Drakonyx's web traffic uses TCP, not QUIC, while an account is linked.
- If the NordVPN app is connected, it already protects Drakonyx. Using both sends traffic through two servers, which is slower.

This uses NordVPN's public server list and account service. Drakonyx isn't made or endorsed by NordVPN, which could change them.

## Privacy

Drakonyx has no accounts, adverts or usage statistics of its own. [PRIVACY.md](PRIVACY.md) lists every service it contacts, and why.

## Build

Needs Rust and the Visual Studio C++ build tools.

    cargo build --release

GitHub also [tests and builds every change](https://github.com/AkiraStryx/drakonyx/actions) from the source here, on its own computers.

To build one for others, use `tools/build-release.ps1` instead: it keeps your Windows user name out of the program.

The browser is `target/release/drakonyx.exe`. To build the installer, raise `version` in `Cargo.toml` and run:

    powershell -ExecutionPolicy Bypass -File tools\make-installer.ps1 target\release\drakonyx.exe

If the linker reports `LNK1104`, the folder path is too long: move the project somewhere shorter.

## Data

Settings, open tabs, bookmarks, history, site permissions, cookies, cached files, filters and the encrypted NordVPN key are in `%LOCALAPPDATA%\Drakonyx`. The web engine also remembers what you type in forms, such as names and addresses. Apart from the key and the passwords, Drakonyx doesn't encrypt its own files, so anyone using your Windows account can read them. Set `EMBER_DATA_DIR` to use another folder; give it an empty one of its own.

## Shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+T, Ctrl+W, Ctrl+Shift+T | New, close, reopen tab |
| Ctrl+Shift+N | New private tab |
| Ctrl+R, Ctrl+Shift+R | Reload, reload without saved files |
| Ctrl+Tab, Ctrl+1 to 9 | Switch tab |
| Ctrl+Shift+Page Up, Page Down | Move the tab left, right |
| Ctrl+L | Address bar |
| Ctrl+H, Ctrl+Shift+O | History, bookmarks |
| Ctrl+D | Bookmark this page |
| Ctrl+Shift+B | Show or hide the bookmarks bar |
| Ctrl+Shift+Del | Clear browsing data |
| Ctrl+Shift+A | Search tabs |
| Ctrl+Shift+E | Sidebar |
| Ctrl+Shift+S, F9 | Screenshot, reading view |
| Ctrl+F, Ctrl+P, Ctrl+J | Find, print, downloads |
| F11, F12 | Full screen, developer tools |

## Code signing policy

Drakonyx is applying to the SignPath Foundation for code signing. **Releases are not signed yet**, so Windows may warn about an unknown publisher. If the project is accepted, this will apply to signed releases:

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

- Authors and reviewers: [AkiraStryx](https://github.com/AkiraStryx)
- Approvers: [AkiraStryx](https://github.com/AkiraStryx)

Signed files will be built by GitHub Actions from the source in this repository, and every release will be approved by hand. See the [privacy policy](PRIVACY.md).

## Licences

`assets/scriptlets.json` is generated from [uBlock Origin](https://github.com/gorhill/uBlock) 1.78.2 (GPL-3.0) and is built into the browser. So Drakonyx is under the [GNU GPL, version 3](LICENSE). The libraries in it keep their own licences, listed in [THIRD-PARTY.txt](THIRD-PARTY.txt); `python tools/make-notices.py` writes that file again. Drakonyx uses Microsoft's WebView2, whose SmartScreen check sends data to Microsoft.

Drakonyx is not connected with Opera, NordVPN or uBlock Origin.

To update it, check out a newer uBlock release, add a `package.json` containing `{"type":"module"}` to it, run `node tools/update-scriptlets.mjs <checkout>`, and rebuild.
