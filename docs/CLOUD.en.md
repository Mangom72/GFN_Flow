# Cloud save (Google Drive)

[한국어](CLOUD.md)

Sign in with your Google account to save macros, visual workflows, settings and game passwords in your Google Drive. Sign in on another PC with the same account to use them there.

## Sign in right away

GFN Flow from the [GitHub releases](https://github.com/Mangom72/GFN_Flow/releases) has GFN Flow's Google app built in. Just select **Sign in with Google** under **Settings → Cloud save**.

## For your own build: make a Google app

This is needed only for your own build or to use your own Google app. Set `GFN_FLOW_GOOGLE_CLIENT_ID` and `GFN_FLOW_GOOGLE_CLIENT_SECRET` when building to put it in the app, or paste it in Settings as below.

GFN Flow needs a Google app (an OAuth client) registered in Google Cloud to reach your Google Drive. It is free and done once.

1. Sign in to the [Google Cloud console](https://console.cloud.google.com/) and create a project, for example `GFN Flow`.
2. Under **APIs & Services → Library**, find **Google Drive API** and select **Enable**.
3. Open **Google Auth Platform** and select **Get started**.
   - App name: `GFN Flow`
   - User support email: your email
   - Audience: **External**
   - Enter a contact email, agree to the policy and select **Create**.
4. Under **Audience**, select **Publish app** so the status is **In production**. In **Testing**, you must sign in again every 7 days.
5. Under **Clients**, select **Create client** and choose **Desktop app** as the application type. Name it and select **Create**.
6. Copy the **Client ID** and **Client secret** shown.

## Sign in from GFN Flow

1. In **Settings → Cloud save**, paste the client ID and client secret and select **Save**.
2. Select **Sign in with Google**. In the browser that opens, choose your Google account and allow access.
   - If Google warns that it has not verified the app, make sure it is the app you made, then select **Advanced → Go to GFN Flow**.
3. From then on, saving is automatic. Changes are uploaded within 30 seconds, and changes from other PCs are downloaded within a few minutes.

On another PC, repeat steps 1–2 with the same client ID and client secret.

## What is saved

| Saved | Not saved |
| --- | --- |
| Macros, accounts and games (`library.json`) | Run history (`history.json`) |
| Visual workflows and their images | VPN profiles |
| Settings (`settings.json`) | This PC's cloud save settings |
| Game accounts and passwords (with **Save game passwords too** on) | |

Everything goes to the hidden app folder of your Google Drive. It does not appear in Drive, and GFN Flow cannot see any other file in your Drive.

## Security

- **By default** your Google account protects the saved content, passwords included. Turn on 2-Step Verification for it.
- **Lock with a sync passphrase** locks everything with a passphrase only you know before it leaves the PC (Argon2id, XChaCha20-Poly1305). Not even Google can read it. Enter the same passphrase on each PC; if you forget it, the cloud copy cannot be recovered.
- The Google sign-in and the sync passphrase are stored only in this PC's Windows Credential Manager.
- **Sign out** asks Google to revoke the sign-in and removes it from this PC.

## When both PCs changed

When this PC and the cloud copy both changed, Settings asks which copy to keep. The other copy is kept in `%LOCALAPPDATA%\MacroStudioNative\state\cloud-backup` on this PC (the last 10). Before a cloud copy is used, this PC's files are copied there too.
