# Poem local builds and distribution

The Poem GitHub repository, release feed, public issue tracker and contact addresses are not configured. Use the current complete source or a Poem APK supplied by the project maintainer.

## Android APK

From the project root on Windows, use the bundled toolchain in the environment directory:

```powershell
.\build.bat :app:assembleDebug
```

The output is app/build/outputs/apk/debug/app-debug.apk and the regular application ID is `jensen.poem`. An upgrade requires the same signing key as the installed app. Do not automatically uninstall an app to resolve a signing conflict.

For isolated device validation, build the independent `jensen.poem.dev` application:

```powershell
.\build.bat -PdevInstall :app:assembleDebug :app:assembleDebugAndroidTest
```

Both builds share an output location. Verify the variant and package before distribution. Other systems need a matching JDK and Android SDK before running `./gradlew :app:assembleDebug`.

## Computer tools

From the source version matching the phone APK:

```sh
pipx install ./tools/poem
poem --version
```

Alternatively run `python3 tools/poem/scripts/poem_cli.py --version` (`py -3` on Windows). Agents supporting Skills can copy the entire tools/poem folder to their skills directory; back up an existing copy first and avoid nesting it twice.

## Account and model settings

Poem retains Happy account sign-in, remote connections and settings synchronization. Reuse existing, synchronized or imported model/API settings. Configure a provider manually only when needed and no valid model exists; first launch does not require entering API settings again. Poem account login and a model provider OAuth sign-in are separate features.

## Updates and feedback

An unconfigured release feed does not download updates. An unconfigured contact does not show the upstream author's QR code. About › Send feedback still supports previewing, copying and sharing diagnostics. Upstream legal attribution remains in NOTICE; third-party component addresses remain with their license notices.
