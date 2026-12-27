<div align="center">

<img src="https://cdn.jsdelivr.net/gh/mudlej/wrappings@eaf2ff3520166d707372f5746768ea9628ab5e20/packaging/com.mudlej.wrappings.svg" width="110" alt="Wrappings logo"/>

# Wrappings

**Choose what each app can reach**

Run your Linux desktop apps in sandboxes, set up in a window. Made by [Mudlej](https://mudlej.com).

[![CI](https://github.com/mudlej/wrappings/actions/workflows/ci.yml/badge.svg)](https://github.com/mudlej/wrappings/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/mudlej/wrappings)](https://github.com/mudlej/wrappings/releases/latest)
[![Licence: GPL v3](https://img.shields.io/badge/licence-GPLv3-blue)](LICENSE)

</div>

> [!WARNING]
> ## Wrappings is still under development
> **Use it at your own responsibility.** Things can break or change between versions, so keep a backup of anything important.

<img src="https://cdn.jsdelivr.net/gh/mudlej/wrappings@eaf2ff3520166d707372f5746768ea9628ab5e20/docs/screenshots/list-and-settings.png" width="100%" alt="The list of sandboxed apps in Wrappings, next to the settings of one of them">

A sandboxed app has a home folder of its own. It cannot see your files, your other apps or your sign-ins unless you allow it.

## Install

Download `wrappings-x86_64.AppImage` from the [latest release](https://github.com/mudlej/wrappings/releases/latest), then:

    chmod +x wrappings-x86_64.AppImage
    ./wrappings-x86_64.AppImage

It adds itself to your application menu, and you can delete the downloaded file. If something is missing on your computer, Wrappings offers to install it.

You need a 64-bit Intel or AMD computer and a desktop that runs on Wayland, such as GNOME or KDE Plasma.

**Supported platforms:** Arch Linux, Fedora, Ubuntu 24.04 or newer, Debian 13 or newer, openSUSE Tumbleweed

## What you can do

- **Open single files without sharing folders.** The app only gets the file you pick in the normal file dialog.
- **Run the same app more than once.** Keep work and home apart, each with its own sign-ins.
- **Hide the normal app** so you do not open it outside its sandbox by mistake.
- **Keep your desktop's look.** Sandboxed apps follow your theme and its light and dark mode.
- **Open web links in a sandbox** when you click them in other apps.
- **Move from bubblejail.** Files, sign-ins and settings are copied, and the original stays as it is.

## Settings

| Setting | What it does |
|---|---|
| Internet | Off, internet only, or internet and local, which includes services on this computer |
| Sound and microphone | Play and record sound. The two cannot be separated |
| Camera | Your desktop asks before the app can use it |
| Screen sharing | You choose what to share each time |
| Notifications | Show messages on your desktop |
| Graphics card | Faster drawing, games and video |
| Folders | Folders the app can always open, or only read |

Brave, Bruno, FreeTube, KeePassXC, Mullvad Browser, Obsidian, PDF Arranger and Waterfox have ready-made settings that were tried with the app itself.

## What to know

- Wrappings makes it much harder for an app to reach your files. No sandbox is perfect, so do not use it to run something you know is harmful.
- "Internet only" keeps the app away from services that only listen on this computer. It can still reach other devices in your network.
- Apps installed as Flatpak or Snap already have a sandbox and cannot be added.
- NVIDIA graphics cards have not been tested.

## From a terminal

    wrappings            # the same in the terminal
    wrappings doctor     # check this computer
    wrappings setup      # install what is missing
    wrappings update     # install the newest release
    wrappings --help     # everything else

If your terminal does not find it, use `~/.local/bin/wrappings`.

## Building from source

You need Rust, [just](https://just.systems), GTK 4 and libadwaita.

    just check      # formatting, lints and tests
    just install    # build and install for you
    just appimage   # the single file, in work/dist

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE).
