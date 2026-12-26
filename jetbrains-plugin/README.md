[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./README.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../docs/ko/JETBRAINS_PLUGIN.md)

# Lattice AI — JetBrains Plugin

Tells the Lattice AI app on this computer which file is open in IntelliJ IDEA, PyCharm, WebStorm and the other JetBrains IDEs from 2025.1 on. The app then types only into the file that was checked, and never into a terminal, a notebook or a running debugger.

It is not in the JetBrains Marketplace yet and does not chat or edit. Those stay in the desktop app and in the [VS Code extension](../vscode-extension/README.md).

## Switch it on

1. Start Lattice AI as an administrator and switch on the pack **Editor and browser connector** in the Library.
2. Build the plugin with `gradle buildPlugin` in this folder. The file is in `build/distributions`.
3. In the IDE open **Settings → Plugins → ⚙ → Install Plugin from Disk** and choose the file.
4. Choose **Tools → Let Lattice AI Check the Open File**. It is off until then. The same menu item turns it off, and the app forgets the file at once.

## What is sent

| Sent | Not sent |
| --- | --- |
| Address and language of the open file, whether it is unsaved, the project folders, whether the project is trusted | The text of the file. Only its SHA-256 goes out |
| Whether a terminal, notebook or debugger is in front | What is in them |

The plugin reads the port and the token of the app from `~/.ltcai/host.json` (`LATTICEAI_HOST_DISCOVERY` names another file) and accepts only `127.0.0.1`. It follows no redirects and uses no proxy. Reports go to `POST /api/documents/reports`, which stores nothing and is open to administrators only. A project that you do not trust in the IDE is reported as such, and the app does not type into it.

## Checks

`gradle test buildPlugin` needs Java 21. It opens files in a real IntelliJ IDEA and checks the reports against the contract of the pack. CI runs it in the job `JetBrains plugin & Firefox extension`.
