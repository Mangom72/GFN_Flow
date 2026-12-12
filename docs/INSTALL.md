# GFN Flow 설치 가이드

[README](../README.md) · [English](INSTALL.en.md) · [최신 다운로드](https://github.com/Mangom72/GFN_Flow/releases/latest)

Windows 10 · 11 (x64)에서 동작합니다. 0.3.0까지의 릴리스는 이전 Python 버전이며, Linux는 0.3.0이 마지막입니다.

## 설치

1. 최신 릴리스에서 ZIP을 받아 압축을 풉니다. 풀기 전에 ZIP의 **속성**에서 **차단 해제**를 선택하면 Windows의 다운로드 경고가 뜨지 않습니다. 프로그램에는 아직 코드 서명이 없습니다.
2. 압축을 푼 폴더에서 **일반 PowerShell**을 열고 실행합니다.

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\Install-Windows.ps1
   ```

3. 시작 메뉴에서 **GFN Flow**를 엽니다.

Windows 로그인 시 실행하려면 `-StartOnSignIn`을, 설치 직후 스튜디오를 열려면 `-Launch`를 붙입니다.

업데이트할 때도 같은 명령을 실행합니다. 이전 Python 버전이 설치되어 있으면 새 버전으로 바꾸며, 매크로·설정·계정은 그대로 씁니다. 이전 버전을 위해 설치했던 MSYS2는 더 이상 쓰지 않습니다.

앱이 비정상 종료되면 `%LOCALAPPDATA%\MacroStudioNative\crash.log`에 원인이 기록됩니다.

## 소스에서 설치

1. [Rust](https://rustup.rs/)를 `stable-x86_64-pc-windows-gnu` 도구 모음으로 설치합니다.
2. [WinLibs](https://winlibs.com/)의 MinGW-w64를 `%USERPROFILE%\dev\winlibs`에 풉니다. 다른 곳에 두려면 환경 변수 `GFN_MINGW`에 `bin` 폴더를 지정합니다.
3. 저장소 폴더에서 같은 설치 명령을 실행하면 빌드한 뒤 설치합니다.

## VPN (선택 사항)

1. [WireGuard for Windows](https://www.wireguard.com/install/)를 설치합니다.
2. GFN Flow를 사용할 Windows 계정으로 **관리자 PowerShell**을 열고, 압축을 푼 폴더에서 전용 서비스를 설치합니다. 소스에서 설치했다면 저장소 폴더에서 실행합니다.

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\Install-Windows-Vpn.ps1
   ```

3. 제공업체에서 서버 하나에 해당하는 WireGuard `.conf`를 받습니다.

   - [NordVPN](https://support.nordvpn.com/hc/en-us/articles/51470867535633)
   - [Proton VPN Free / Plus](https://protonvpn.com/support/wireguard-configurations)
   - [Mullvad](https://mullvad.net/en/help/wireguard-app-windows)
   - [Surfshark](https://support.surfshark.com/hc/en-us/articles/6586553044498)

4. **설정 → VPN**에서 파일에 맞는 제공업체와 국가를 고른 후 가져옵니다. **이 프로필 사용**을 누르면 F10에서 사용할 수 있습니다.

서비스를 업데이트할 때도 같은 명령을 실행합니다. 등록한 프로필과 설정은 유지되고, 연결된 VPN은 끊기지 않습니다.

**재부팅 후 VPN 자동 연결**을 켜면 Windows 시작 시 선택한 프로필을 연결합니다. 기본값은 꺼짐입니다. 같은 부팅 중 F10으로 해제하면 자동으로 다시 연결하지 않습니다.

NordVPN 일본 프로필에서는 하위 옵션 **시작할 때 VPN 서버 비교**를 켤 수 있습니다. 비교에서 가장 좋은 VPN 서버로 연결합니다. 비교에 실패하거나 GFN이 이미 실행 중이면 기존 서버를 사용합니다.

VPN을 연결한 상태에서 활성 프로필을 바꾸려면 F10으로 먼저 연결을 끊습니다. 국가와 서버는 요금제에 따라 달라집니다. 설정 파일에는 개인 키가 있으므로 공개 저장소나 이슈에 올리지 마십시오.

## 다운로드 확인

ZIP의 SHA-256이 같은 릴리스의 `.sha256` 파일과 일치하는지 확인할 수 있습니다. 파일 이름은 다운로드한 버전에 맞게 바꿉니다.

```powershell
Get-FileHash -Algorithm SHA256 .\GFN_Flow-x.y.z.zip
```
