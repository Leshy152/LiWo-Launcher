# LiWo Launcher

LiWo is an independent Rust desktop launcher for the Light of the World community. It sets up a NeoForge profile, checks signed mod catalogs, connects players to LiWo and offers optional startup diagnostics. Not affiliated with Mojang or Microsoft. Minecraft and game assets are not licensed by this repository.

[Project website](https://glg-studio.com/launcher) · [Privacy](PRIVACY.md) · [Code signing policy](SIGNING.md)

## Source edition

Based on 1.4.64. The existing distribution predates this repository. This source edition separates four external Java game mods from the launcher and adds Windows version metadata. It is not a byte-for-byte copy of the earlier distribution. No server code, player files, credentials, private signing keys, Minecraft binaries or game mods are included.

Use stable Rust, Python 3 and a native toolchain. Windows builds use x64 MSVC with the Windows SDK and rc.exe on PATH or x64 GNU with windres. Linux needs the build tools, pkg-config, OpenSSL development headers and Wayland/X11 development packages. On macOS use Xcode command line tools.

    python prepare.py
    cargo test --locked --release
    cargo build --locked --release --bin liwo

The preparation script reads only the public TLS certificate from the existing distribution over HTTPS and verifies its SHA-256. The build checks it again. Keep this generated file out of version control. See [Windows build](build-windows.ps1) for the updater and Store variants. Never give public build jobs access to signing secrets.

At game setup, missing LiWo game components are retrieved using bounded HTTP ranges from the pinned 1.4.64 distribution on glg-studio.com. Each mod is checked against an independent SHA-256 before use. The distribution container is never run by this step. These game dependencies remain separately licensed. An online integration check is available with `cargo test --locked --release --lib live_components -- --ignored`.

## License

LiWo launcher and updater source in this repository is available under [GPL-3.0-only](LICENSE). Third-party dependencies retain their respective licenses. No permission to impersonate the official distribution is granted. Forks should use their own service configuration and update trust roots.

## Для игроков

Обычные загрузки доступны на [сайте проекта](https://glg-studio.com/launcher). Для удаления профиля используйте настройки лаунчера. Перед удалением сохраните личные миры и снимки экрана. Удаление приложения Store может удалить данные его локального профиля. Не публикуйте пароли, ключи или полные журналы в Issues.

## Microsoft Store edition (Windows x64)

After preparing the source as above, set `$env:LIWO_MSIX_BUILD='1'` in PowerShell and build with `cargo build --locked --release --bin liwo`. This edition manages a separate modpack folder. App updates are handled by the Store. It does not launch Java directly or receive Microsoft credentials. The official Minecraft Launcher handles game sign-in and entitlement. LiWo does not enforce server-side ownership.

1. Install Minecraft Launcher, sign in with an account licensed for Java Edition, launch vanilla 1.21.1 once and close both the game and launcher.
2. Install NeoForge 21.1.266 (Install client, Java 21). Download the pack in LiWo and copy its game directory using the home screen button.
3. In Minecraft Launcher create an installation named LiWo, select neoforge-21.1.266 and paste that directory. Select LiWo and play. Back up personal saves before removing the Store app.
