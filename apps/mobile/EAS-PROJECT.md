# EAS / Expo project identity

- App display `name` is **Mitsuro**.
- **Both** mobile store identifiers now use **`io.mitsuro.mobile`**:
  - Android `package`: `io.mitsuro.mobile`
  - Apple iOS / iPadOS `bundleIdentifier`: `io.mitsuro.mobile` (migrated away from the legacy `io.krusty.mobile` / `ascAppId: 6761496828` TestFlight app; install side-by-side next to older `io.krusty.mobile` builds while keeping both `mitsuro://` and `krusty://` deep links).
- Liquid Glass strategy:
  - **iOS / iPadOS**: standard native Apple `expo-glass-effect` (`GlassView` / `UIGlassEffect` on iOS 26+, `BlurView` fallback on earlier iOS).
  - **Android**: custom O(1) shared RenderNode `mitsuro-backdrop-blur` (`MitsuroGlassLensView` + `MitsuroBackdropTargetView`).
- App `slug` is currently **`krusty`** so it stays linked to the existing Expo project
  bound by `extra.eas.projectId` (`6e327449-af3c-4138-b1c4-7ceca2baf243`) and its newly generated `io.mitsuro.mobile` Android upload keystore.

## Distribution profiles (`eas.json`)

- **Android `preview`** (`distribution: "internal"`, `buildType: "apk"`, `autoIncrement: true`): produces a signed installable APK hosted on Expo with a shareable download link / QR code for direct tester installation.
- **Android `production`** (`buildType: "app-bundle"`, `autoIncrement: true`): produces a signed Google Play `.aab` bundle for Google Play Internal Testing (`submit.production.android.track = "internal"`). The first `.aab` for `io.mitsuro.mobile` must be uploaded manually once in Google Play Console before `eas submit --platform android --profile production` can automate subsequent uploads.
- **iOS `production`** (`autoIncrement: true`): produces a signed App Store / TestFlight `.ipa` for `io.mitsuro.mobile`. After creating the new `io.mitsuro.mobile` app in App Store Connect, set `submit.production.ios.ascAppId` in `eas.json` and link an App Store Connect API Key (`.p8`) in `eas credentials -p ios` for zero-2FA TestFlight submissions.

## Switching the Expo dashboard slug to `mitsuro`

EAS fails when `app.json` slug disagrees with the Expo project slug for the
linked `projectId`:

```
Slug for project identified by "extra.eas.projectId" (krusty)
does not match the "slug" field (mitsuro)
```

To finish renaming the Expo project slug without losing the `io.mitsuro.mobile` signing credentials:

1. Open `https://expo.dev/accounts/j-burgess/projects/krusty/settings` and rename the project slug from `krusty` → `mitsuro` (keeps the same `projectId` and Android upload keystore).
2. Update `"slug": "mitsuro"` in `apps/mobile/app.json`.
