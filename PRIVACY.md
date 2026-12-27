# Privacy

Drakonyx has no accounts, adverts or usage statistics of its own, and its makers receive nothing about you or what you do with it. Like any browser, it contacts other services to do its work. As with every connection, they see your internet address, or the VPN's if you use the NordVPN link.

## What Drakonyx contacts by itself

| What | When | What is sent |
|---|---|---|
| **GitHub**, for updates of Drakonyx | At most every 6 hours while it is open | A plain request for the newest version. The check can't be switched off; installing by itself can, in Settings > Updates |
| **easylist.to and GitHub**, for block lists | When a list is due: most after 4 days, some after 8 hours | A plain request for the list. Lists you add come from the address you gave |
| **Google or Opera**, for updates of your extensions | Once a day, only if you have extensions | Which extensions you have, and the engine's version |
| **NordVPN**, for the VPN | Only if you link an account | Your access token, once, to link the account; afterwards requests for the server list, and your traffic while the VPN is on |

## The web engine

Pages are shown by Microsoft Edge WebView2, a part of Windows. Its SmartScreen sends information about sites and downloads to Microsoft to warn you of dangerous ones, and WebView2 may send Microsoft diagnostic data. Windows Settings > Privacy & security > Diagnostics & feedback controls the optional part. Drakonyx keeps the engine's crash reports on your PC. See [Microsoft's privacy statement](https://aka.ms/privacy).

## When you use it

- **Websites** you open get what every browser sends them, and follow their own privacy policies. So do sites in the sidebar.
- **Searches** go to the search engine you chose. What you type in the address bar isn't sent anywhere before you press Enter: suggestions come from your own history and bookmarks.
- **Extensions** follow the policies of those who make them. Drakonyx shows what one may do before you add it.
- **Report a broken site** fills in a report on GitHub. You see it first, and nothing is published until you submit it there.

## What stays on your PC

Bookmarks, history, open tabs, settings, cookies and passwords are kept in your Windows account's own folder (see "Data" in the [README](README.md)). Passwords and kept sign-ins are encrypted by Windows. Nothing is synchronised. Private tabs leave no history. When you uninstall Drakonyx, it asks whether to keep or delete this data.

Questions: open an [issue](https://github.com/AkiraStryx/drakonyx/issues). Issues are public, so leave out anything private.
