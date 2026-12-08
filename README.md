\# Puerh · The Teahouse



A lightweight, native Rust companion overlay and kill-switchable ad-blocked browser for \*\*League of Legends\*\*.



\## Features

\- \*\*Click-Through Gongfu Overlay (`F8`):\*\* Transparent always-on-top HUD with global `F8` layout unlock/drag mode.

\- \*\*Champ Select Scouting \& Auto-Runes:\*\* Detects LCU Champ Select state, shows allied roles/Riot IDs, generates OP.GG Multi-Search links, and automatically imports/applies rune pages from Onetricks.gg (with OP.GG fallback).

\- \*\*Live Match Telemetry:\*\* Tracks CS/min pace, unspent gold, K/D/A, enemy scoreboard items, and synced Dragon / Voidgrubs / Herald / Baron timers via Riot's local Live Client Data API.

\- \*\*Opt-In Auto-Accept:\*\* Automatically accepts Ready Checks when enabled.

\- \*\*Zero-Bloat Kill-Switch Browser:\*\* Embedded Edge WebView2 split-screen (`Onetricks.gg` + `OP.GG`) powered by Brave's `adblock-rust` engine—completely unloads from RAM (`0 MB` browser footprint) when toggled off.



\## Portable Download (No Rust Required)

1\. Go to the \*\*\[Releases](../../releases)\*\* page on the right.

2\. Download \*\*`Puerh-v0.1.0-windows-x64.zip`\*\* (or \*\*`puerh.exe`\*\*).

3\. Extract anywhere (e.g., `C:\\Tools\\Puerh\\`) and run \*\*`puerh.exe`\*\*. No installation required; settings and filter caches are stored in `%APPDATA%\\Puerh`.



> \*\*Note:\*\* Requires Windows 10/11 with Microsoft Edge WebView2 Runtime (pre-installed on Windows 11).



\## Building from Source

```powershell

git clone \[https://github.com/](https://github.com/)<YOUR\_USERNAME>/Puerh.git

cd Puerh

cargo build --release

