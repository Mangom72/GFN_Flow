# Cloud save (Google Drive)

[한국어](CLOUD.md)

Sign in with your Google account to save macros, visual workflows, settings and game passwords in your Google Drive. Sign in on another PC with the same account to use them there.

## Sign in

1. Under **Settings → Cloud save**, select **Sign in with Google**. In the browser that opens, choose your Google account and allow access.
2. From then on, saving is automatic. Changes are uploaded within 30 seconds, and changes from other PCs are downloaded within a few minutes.

On another PC, sign in with the same Google account.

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

## For your own build

The Google app used for cloud save is built into GFN Flow from the [GitHub releases](https://github.com/Mangom72/GFN_Flow/releases). To use cloud save in your own build, make a Google app (an OAuth client) in Google Cloud and build it in.

1. In the [Google Cloud console](https://console.cloud.google.com/), create a project and enable **Google Drive API** under **APIs & Services → Library**.
2. In **Google Auth Platform**, select **Get started** with the audience **External**, then select **Publish app** under **Audience** so the status is **In production**.
3. Under **Clients**, create a client of the type **Desktop app**.
4. Before building, set `GFN_FLOW_GOOGLE_CLIENT_ID` and `GFN_FLOW_GOOGLE_CLIENT_SECRET` to its client ID and client secret.
