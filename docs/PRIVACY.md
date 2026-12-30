# 개인정보처리방침 / Privacy Policy

[한국어](#한국어) · [English](#english)

## 한국어

GFN Flow는 사용자의 PC에서 실행되는 프로그램입니다. 개발자는 서버를 운영하지 않으며 사용자의 정보를 받거나 보관하지 않습니다.

### Google 계정 연결 (클라우드 저장)

사용자가 **설정 → 클라우드 저장**에서 Google로 로그인한 경우에만 다음 권한을 사용합니다.

- **Google 드라이브 앱 데이터 폴더** (`drive.appdata`): GFN Flow 전용 숨김 폴더에 매크로, 비주얼 워크플로, 설정, 그리고 사용자가 허용한 경우 게임 계정과 비밀번호를 저장하고 읽습니다. 드라이브의 다른 파일은 보거나 바꾸지 않습니다.
- **이메일 주소** (`openid`, `email`): 설정 화면에 로그인한 계정을 표시하는 데만 씁니다.

이 정보는 사용자의 PC와 사용자의 Google 드라이브 사이에서만 오가며, 개발자나 제3자에게 전달되지 않습니다. 광고나 분석에 쓰지 않습니다. 동기화 암호를 켜면 올리기 전에 사용자만 아는 암호로 잠급니다.

Google 로그인 정보와 동기화 암호는 사용자 PC의 Windows 자격 증명 관리자에만 저장합니다. **로그아웃**을 누르면 Google에 권한 폐기를 요청하고 PC에서도 지웁니다. [Google 계정의 서드파티 연결](https://myaccount.google.com/connections)에서도 언제든 권한을 해제할 수 있습니다. 드라이브의 앱 데이터는 Google 드라이브 설정의 **앱 관리**에서 삭제할 수 있습니다.

GFN Flow가 Google API에서 받은 정보를 사용하고 다른 앱으로 전송하는 방식은 제한된 사용 요구사항을 포함한 [Google API 서비스 사용자 데이터 정책](https://developers.google.com/terms/api-services-user-data-policy)을 준수합니다.

### 그 밖의 통신

- **Discord에 게임 표시**를 켜면 게임 이름을 이 PC의 Discord 앱에 전달하고, Discord의 게임 목록을 discord.com에서 받습니다. 게임 이름이 한국어라 그 목록에 없으면 GFN의 한국어·영어 게임 목록을 nvidia.com에서 받아 이 PC에서 비교합니다. 하고 있는 게임의 이름은 두 사이트에 보내지 않습니다.
- VPN 기능은 사용자가 고른 VPN 제공업체의 서버에 연결합니다.

### 문의

gfnflow-support@googlegroups.com

## English

GFN Flow runs on the user's PC. The developer runs no server and does not receive or keep any user information.

### Google account (cloud save)

Only when the user signs in with Google under **Settings → Cloud save**, GFN Flow uses:

- **The Google Drive app data folder** (`drive.appdata`): a hidden folder only GFN Flow can use, to save and read macros, visual workflows, settings and, if the user allows it, game accounts and passwords. No other file in Drive is read or changed.
- **The email address** (`openid`, `email`): only to show the signed-in account in Settings.

This data moves only between the user's PC and the user's own Google Drive. It is never sent to the developer or any third party and is not used for advertising or analytics. With a sync passphrase, it is locked with a passphrase only the user knows before upload.

The Google sign-in and the sync passphrase are stored only in Windows Credential Manager on the user's PC. **Sign out** asks Google to revoke access and removes them from the PC. Access can also be removed at any time under [third-party connections](https://myaccount.google.com/connections) of the Google account, and the app data can be deleted under **Manage apps** in Google Drive settings.

GFN Flow's use and transfer to any other app of information received from Google APIs will adhere to the [Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy), including the Limited Use requirements.

### Other connections

- With **Show the game on Discord** on, the game name is passed to the Discord app on this PC, and Discord's game list is downloaded from discord.com. When the game has a Korean title that is not on that list, GFN's Korean and English game lists are downloaded from nvidia.com and compared on this PC. The name of the game you play is not sent to either site.
- The VPN feature connects to the servers of the VPN provider the user chooses.

### Contact

gfnflow-support@googlegroups.com
