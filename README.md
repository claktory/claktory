# Claktory

Claktory is an app on your own computer where AI agents work for you as a team and reach you on your phone when they need you. Rivet, the first agent in every Claktory, builds your team from one message. Each agent has a name, a role and a model, and keeps its conversation across days.

Claktory is free. Your agents use your Claude, ChatGPT or Grok plan, or an API key. Your conversations, files and keys stay on your own computer.

Claktory is made by Copium Labs Ltd, London (company number 15778277). Website: https://claktory.com

## Install

- **Mac** (M1 or newer, macOS 12 or later): download it from https://claktory.com/download, open Claktory.dmg and drag Claktory into Applications.
- **Windows 11 PC** (x64): download Claktory-Setup.exe from https://claktory.com/download. The installer isn't code-signed yet; https://claktory.com/docs/install-windows says how to keep it.
- **Linux server** (x86_64 or aarch64, with systemd): run this as your own user, then approve the new Claktory in Needs you on your phone, iPad or Mac.

  ```
  curl -fsSL https://claktory.com/install.sh | bash -s -- --email you@example.com
  ```

  Full steps: https://claktory.com/docs/install-linux
- **iPhone and iPad:** [App Store](https://apps.apple.com/app/id6837053917). **Android:** test build at https://claktory.com/android. They connect to the Claktory on your computer.

## Learn more

- Docs: https://claktory.com/docs
- Security: https://claktory.com/security
- Claktory compared with other tools: https://claktory.com/compare
- For AI assistants: https://claktory.com/llms.txt
- Changelog: https://claktory.com/changelog

## This repository

This repository keeps past Claktory releases available to download.

New releases (v0.1.38 and later) are published at https://download.claktory.com, and Claktory updates itself from there. This repository keeps v0.1.36 and earlier.

Claktory is free to use under the PolyForm Shield License 1.0.0 in [LICENSE.md](LICENSE.md), which covers the released apps, installers and packages. Claktory's source code isn't public. If your organization would like to inspect it, email us at hello@claktory.com.
