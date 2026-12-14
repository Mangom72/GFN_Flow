<p align="center"><img src="assets/gfn-flow.png" alt="" width="96" height="96"></p>
<h1 align="center">GFN Flow</h1>

<p align="center">
  <strong>게임별 매크로와 로그인을, F9 하나로.</strong><br>
  GeForce NOW를 위한 Windows 데스크톱 유틸리티
</p>

<p align="center">
  <a href="https://github.com/Mangom72/GFN_Flow/releases/latest"><img alt="최신 릴리스" src="https://img.shields.io/github/v/release/Mangom72/GFN_Flow?style=flat-square&color=b9b2ef"></a>
  <a href="https://github.com/Mangom72/GFN_Flow/actions/workflows/windows.yml"><img alt="Windows 검사 상태" src="https://github.com/Mangom72/GFN_Flow/actions/workflows/windows.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="MIT 라이선스" src="https://img.shields.io/badge/license-MIT-8cc8aa?style=flat-square"></a>
</p>

<p align="center">
  <a href="https://github.com/Mangom72/GFN_Flow/releases/latest"><strong>다운로드</strong></a>
  · <a href="docs/INSTALL.md">설치 가이드</a>
  · <a href="#빠른-시작">빠른 시작</a>
  · <a href="#문제-해결">문제 해결</a>
  · <a href="docs/README.en.md">English</a>
</p>

<p align="center">
  <img src="docs/images/studio.png" alt="매크로 스튜디오 라이브러리에 게임별 로그인 매크로와 일반 매크로가 정리된 화면" width="860">
</p>

<p align="center"><sub>가상 데이터로 촬영한 앱 화면입니다. 이전 버전에서 찍어 세부 모양은 조금 다를 수 있습니다. 새로 설치하면 게임·계정·매크로가 비어 있습니다.</sub></p>

GeForce NOW(GFN)로 게임을 하다 보면 같은 로그인, 같은 메뉴 조작을 매번 반복하게 됩니다. GFN Flow는 지금 실행 중인 GFN 게임을 알아보고, 그 게임에 맞춰 둔 매크로만 골라서 보여줍니다. 매크로는 직접 녹화하거나 편집할 수 있고, 게임 화면에서 **F9** 한 번으로 실행하고 중지합니다.

## 주요 기능

| 기능 | 할 수 있는 일 |
| --- | --- |
| **게임별 매크로** | 키 입력·클릭·드래그·휠·대기를 녹화하거나 편집하고, 그 게임 안에서만 재생합니다. |
| **첫 F9 로그인** | 게임을 켜고 처음 누른 F9로 그 게임의 로그인 매크로를 한 번 실행합니다. |
| **여러 계정** | 로그인 매크로 하나로 계정만 바꿔 씁니다. 계정이 둘 이상일 때만 고르는 창이 뜹니다. |
| **화면 인식 자동화** | 지정한 이미지가 게임 화면에 나타나면 클릭·키 입력·매크로 실행으로 이어갑니다. |
| **잠수 방지** | 입력이 없으면 GFN이 연결을 끊는 것을 막기 위해 주기적으로 마우스를 살짝 움직입니다. |
| **VPN 프로필** | 제공업체·국가별 WireGuard 설정을 저장하고 F10으로 연결·해제합니다. |
| **Discord 게임 표시** | Discord 상태에 GeForce NOW 대신 지금 하는 게임을 표시합니다. 표시할 게임을 직접 고를 수도 있습니다. |
| **게임 인식 관리** | 인식된 게임 목록을 보고, 인식하지 않을 게임은 블랙리스트로 보냅니다. |

ⓘ에 마우스를 올리거나 누르면 동작 방식이 나옵니다. 한국어·영어 화면과 세 가지 위젯 크기를 지원합니다.

## 요구 사항

- **Windows 10 · 11 (x64)**. 별도 런타임은 필요 없습니다.
- GeForce NOW 앱. VPN 기능을 쓰려면 [WireGuard for Windows](https://www.wireguard.com/install/)도 설치합니다.

## 설치

1. [최신 릴리스](https://github.com/Mangom72/GFN_Flow/releases/latest)에서 ZIP을 받아 압축을 풉니다. 풀기 전에 ZIP의 **속성**에서 **차단 해제**를 선택하면 Windows의 다운로드 경고가 뜨지 않습니다.
2. 압축을 푼 폴더에서 PowerShell을 열고 실행합니다.

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\Install-Windows.ps1 -StartOnSignIn
   ```

3. 시작 메뉴에서 **GFN Flow**를 엽니다.

VPN 서비스 설치와 다운로드 검증은 [설치 가이드](docs/INSTALL.md)를 참고하십시오.

## 빠른 시작

<img src="docs/images/picker.png" alt="게임이 인식된 F9 팝업. 매크로 목록 아래에 이 게임 매크로 녹화 버튼이 있다" width="320" align="right">

1. GeForce NOW에서 게임을 켜고 **F9**를 누릅니다. 그 게임의 매크로 목록이 팝업으로 뜹니다.
2. **이 게임 매크로 녹화**를 누릅니다. 게임 이름으로 새 매크로가 만들어지고, 화면 오른쪽 위에 녹화 대기 안내가 뜹니다.
3. 게임 창을 클릭해 맨 앞에 두고 **F9**를 누르면 녹화가 시작됩니다. 할 동작을 한 뒤 **F9**를 다시 누르면 끝납니다.
4. 열린 편집기에서 녹화된 동작을 확인하고 **매크로 저장**을 누릅니다.
5. 이제 게임에서 **F9** → 매크로를 고르면 실행됩니다. 실행 중 **F9**를 누르면 멈춥니다.

녹화는 최대 5분, 동작 1,000개까지입니다. 녹화 중에 게임 창을 벗어나도 멈춥니다. 동작을 직접 넣으려면 **매크로 스튜디오 → 새 매크로 → 동작**에서 **동작 추가**를 사용합니다.

<br clear="right">

## 사용 안내

### F9가 열리는 조건

**설정 → F9 동작 → F9로 목록 열기 조건**에서 고릅니다.

| 선택 | F9가 팝업을 여는 때 |
| --- | --- |
| 항상 | 어느 앱에서든 |
| GFN 실행 중 | GFN 런처나 게임이 켜져 있을 때(뒤에 있어도) |
| GFN 창에 포커스가 있을 때 | GFN 창이 선택되어 있을 때만 |
| GFN 게임 실행 중 | GFN 게임이 인식되어 있을 때(뒤에 있어도) |

**첫 F9에 로그인 매크로 실행**을 끄면 F9가 항상 목록부터 엽니다. **일반 매크로 완료 후 목록 다시 열기**를 켜면 매크로가 끝난 뒤 다음 매크로를 바로 고를 수 있습니다.

### 로그인 매크로와 여러 계정

로그인에는 **텍스트 입력** 대신 **저장된 계정 입력**·**저장된 비밀번호 입력** 동작을 쓰십시오. 아이디와 비밀번호는 매크로 파일이 아니라 시스템 자격 증명 저장소에 들어갑니다.

같은 게임에 계정을 추가하려면 로그인 매크로를 열고 **설정 → 계정 및 비밀번호 → 로그인 계정 관리 → 프로필 추가**를 누릅니다. 동작 순서는 그대로 공유하고 계정만 따로 저장합니다. 계정이 둘 이상이면 F9 자동 로그인과 수동 실행 모두에서 계정을 고르는 창이 뜹니다.

<p align="center">
  <img src="docs/images/accounts.png" alt="계정이 여러 개일 때만 나타나는 로그인 프로필 선택창" width="360">
</p>

### 화면 인식 자동화

버튼처럼 언제 나타날지 모르는 것이 게임 화면에 보이면 대신 클릭하거나 키를 누르거나 매크로를 실행합니다. 매크로 스튜디오의 **화면 인식 자동화** 탭에서 만듭니다.

1. **새 자동화**를 누르고, 기다릴 버튼이 게임 화면에 보일 때 **게임 화면 캡처**를 누릅니다. 3초 뒤에 찍습니다.
2. 캡처한 화면에서 기다릴 부분을 드래그하고 **이 부분 사용**을 누릅니다. **찾아보기**로 게임에서 잘 찾는지 확인할 수 있습니다. 확인할 때는 입력을 보내지 않습니다.
3. 나타나면 할 일을 고릅니다. 처음에는 **찾은 이미지 클릭**으로 되어 있습니다.
4. **저장하고 시작**을 누릅니다. <kbd>F9</kbd>를 누르면 일시정지합니다.

단계를 더하면 위에서부터 차례로 실행합니다. 정한 시간 안에 이미지가 나타나지 않으면 자동화를 멈추거나 다음 단계로 넘어갑니다. **이 게임을 열면 저절로 시작**을 켜면 게임을 열 때마다 한 번 시작합니다. 이미지는 내 PC에서만 비교하고 화면을 어디에도 보내지 않습니다.

### 잠수 방지

GFN은 약 8분 동안 입력이 없으면 연결을 끊습니다. F9 팝업 아래쪽 도구 모음의 잠수 방지 버튼을 켜면 마우스를 주기적으로 살짝 움직이고(5분마다), 직접 플레이 중일 때는 기다립니다. **설정 → 잠수 방지 → 잠수 방지 작동 범위**에서 범위를 고릅니다. **항상**은 GFN이 다른 창 뒤나 다른 가상 데스크톱에 있어도 1초쯤 그쪽으로 전환해 움직인 뒤 돌아오고, **지금 쓰는 데스크톱에서만**은 지금 데스크톱의 GFN만, **GFN이 앞에 있을 때만**은 전환하지 않습니다. 위젯은 어느 데스크톱으로 옮겨도 따라옵니다.

### VPN (선택 사항)

**NordVPN · Proton VPN Free/Plus · Mullvad · Surfshark**에서 받은 단일 서버 WireGuard `.conf`를 등록합니다. **설정 → VPN**에서 제공업체와 국가를 고르고 **.conf 가져오기** → **이 프로필 사용**을 누르면 F10이 그 프로필로 연결합니다. GFN 경로만 VPN으로 보내고 일반 인터넷 경로는 그대로 둡니다.

<details>
<summary><strong>VPN 설정 화면과 설치 조건</strong></summary>

<p align="center">
  <img src="docs/images/vpn.png" alt="VPN 제공업체와 국가, 사용할 프로필을 설정하는 화면" width="390">
</p>

WireGuard와 전용 VPN 서비스를 처음 설치할 때만 관리자 권한이 필요합니다. 이후 프로필 등록·변경과 F10 연결은 일반 권한으로 동작합니다. **재부팅 후 VPN 자동 연결**을 켜면 앱을 열기 전에도 Windows 시작 시 선택한 프로필에 연결합니다. 자세한 절차는 [VPN 설치 가이드](docs/INSTALL.md#vpn-선택-사항)에 있습니다.

</details>

### Discord 게임 표시

**설정 → Discord → Discord에 게임 표시**를 켜면 Discord 상태의 첫 줄에 GFN에서 하는 게임이 나옵니다. 기본값은 꺼짐입니다. GeForce NOW 설정의 연결 항목에서 Discord를 꺼 두십시오. 켜져 있으면 GeForce NOW와 게임이 함께 표시됩니다.

GFN 게임 안에서 다른 게임을 실행했다면 F9 팝업 아래쪽의 컨트롤러 버튼을 누르고 그 게임을 이름이나 ID로 검색해 고릅니다. 선택은 GFN 게임마다 기억하고, **표시 안 함**도 고를 수 있습니다.

**표시 방식**의 **그 게임으로 표시**는 Discord 목록에 있는 게임을 그 게임의 ID와 아이콘으로 표시하며 따로 준비할 것이 없습니다. **내 Discord 앱으로 표시**는 [Discord 개발자 페이지](https://discord.com/developers/applications)에서 만든 애플리케이션의 ID로 모든 게임을 표시하며, 목록에 없는 이름도 쓸 수 있습니다. 토큰이나 Client Secret은 필요 없습니다.

### 게임 인식과 블랙리스트

GFN Flow는 인식한 게임을 기억해 두었다가 매크로의 게임으로 고를 수 있게 합니다. **설정 → 게임 인식**에서 다시 인식되지 않길 원하는 게임을 **인식된 게임 삭제**로 블랙리스트에 보내고, 블랙리스트에서 되돌릴 수 있습니다. 매크로는 지워지지 않습니다.

### 단축키

| 기본 키 | 동작 |
| --- | --- |
| <kbd>F9</kbd> | 매크로 목록 열기 / 녹화 시작·끝 / 실행 중지 |
| <kbd>F10</kbd> | 선택한 VPN 연결·해제 |
| <kbd>F12</kbd> | GFN 창이 앞에 있을 때 Windows 모바일 핫스팟 켜기·끄기 |
| <kbd>Ctrl</kbd> + <kbd>1</kbd>–<kbd>3</kbd> | 스튜디오 탭 이동(라이브러리 · 실행 기록 · 화면 인식 자동화) |
| <kbd>Ctrl</kbd> + <kbd>N</kbd> / <kbd>S</kbd> / <kbd>F</kbd> | 새 매크로 / 저장 / 검색 |
| <kbd>Esc</kbd> | 이전 화면으로 |

**설정 → 단축키**에서 F9·F10·F12와 잠수 방지 켜기·끄기를 F1–F12와 Ctrl·Alt·Shift 조합으로 바꿀 수 있습니다. F9를 뺀 나머지는 지워서 미지정으로 둘 수 있습니다.

매크로마다 단축키도 줄 수 있습니다. 매크로 스튜디오의 매크로 설정에서 **단축키**를 누르고 키를 누르면, GFN에서 그 게임 창이 앞에 있을 때 그 키로 매크로가 실행됩니다. 같은 게임 안에서는 키가 겹칠 수 없고 다른 게임과는 겹쳐도 됩니다. 설정의 앱 단축키로 쓰는 키는 고를 수 없습니다.

자주 쓰지 않는 도구는 F9 팝업 도구 모음의 **⋮ (도구 더 보기)** 메뉴에 있습니다. **로그인 위치 보정**은 게임을 연 상태에서 로그인 클릭 위치를 다시 기록하고(<kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Space</kbd>로 기록, F9로 취소), **GeForce NOW 강제 재시작…**은 확인을 거쳐 GFN을 껐다 다시 켭니다.

<details>
<summary><strong>스튜디오 탭 전환 보기</strong></summary>

<p align="center">
  <img src="docs/images/tabs.gif" alt="스튜디오의 탭 제목과 본문이 함께 전환되는 모습" width="860">
</p>

**설정 → 화면 전환 애니메이션**을 끄면 즉시 전환합니다. [편집기 정지 화면 보기](docs/images/editor.png)

</details>

## 개인정보와 보안

- 아이디와 비밀번호는 Windows 자격 증명 관리자에 저장합니다. 저장한 비밀번호는 편집기에 다시 표시되지 않습니다.
- 매크로 내보내기에는 계정 이름, 추가 계정 프로필, 비밀번호가 들어가지 않습니다. 단 **텍스트 입력** 동작의 내용은 그대로 들어가므로 로그인 정보는 저장된 계정·비밀번호 동작으로 넣으십시오.
- 녹화 중 화면에 표시되는 최근 동작에서 글자 키는 가려집니다. 녹화 내용은 저장하기 전까지 메모리에만 있습니다.
- **Discord에 게임 표시**를 켜면 지금 하는 게임이 Discord 상태로 다른 사람에게 보입니다. 이 PC의 Discord 앱에만 전달하며, 게임 목록은 discord.com에서 일주일에 한 번 받습니다.
- VPN `.conf` 파일에는 개인 키가 있습니다. 공개 저장소나 이슈에 올리지 마십시오.

## 문제 해결

<details>
<summary><strong>F9를 눌러도 팝업이 뜨지 않습니다</strong></summary>

**설정 → F9 동작 → F9로 목록 열기 조건**을 확인하십시오. "GFN 게임 실행 중"이면 게임이 인식된 뒤에만 열립니다. F9를 다른 키로 바꿨다면 **설정 → 단축키**에서 확인할 수 있습니다. 블랙리스트에 있는 게임은 인식되지 않습니다.
</details>

<details>
<summary><strong>녹화 대기 중에 F9를 눌러도 녹화가 시작되지 않습니다</strong></summary>

매크로에 지정한 게임 창이 맨 앞에 있어야 합니다. 다른 창이 앞에 있으면 녹화 대신 스튜디오가 다시 열리고 안내가 나옵니다. 게임 창을 한 번 클릭한 뒤 F9를 누르십시오.
</details>

<details>
<summary><strong>로그인 매크로가 엉뚱한 곳을 클릭합니다</strong></summary>

게임 해상도나 창 크기가 바뀌면 위치가 어긋날 수 있습니다. 게임을 연 상태에서 **⋮ → 로그인 위치 보정**으로 다시 기록하십시오. 직접 만든 매크로는 편집기의 **고급 설정**에서 기준 해상도를 확인할 수 있습니다.
</details>

<details>
<summary><strong>VPN 프로필을 바꿀 수 없습니다</strong></summary>

연결된 상태에서는 활성 프로필을 바꿀 수 없습니다. F10으로 먼저 연결을 끊고 **이 프로필 사용**을 누르십시오.
</details>

해결되지 않으면 [이슈](https://github.com/Mangom72/GFN_Flow/issues)에 증상과 Windows 버전, 앱 버전을 남겨 주십시오. 로그나 스크린샷에 계정 정보나 VPN 키가 보이지 않는지 확인해 주십시오.

## 개발

Rust와 egui로 만들었습니다. 소스는 `rust` 폴더에 있습니다.

| 폴더 | 내용 |
| --- | --- |
| `core` | 설정, 매크로 라이브러리, 게임 인식, 재생, 이미지 비교 |
| `windows` | 입력, 단축키, 트레이, 위젯, 자격 증명 |
| `vpn` | VPN 프로필, 서버 비교, `GFNFlowVpn` 서비스 |
| `app` | 화면과 전체 동작 |

```powershell
.\rust\cargo.ps1 test
.\rust\cargo.ps1 build --release
```

[`rust/cargo.ps1`](rust/cargo.ps1)에 필요한 도구가 적혀 있습니다. 배포용 ZIP은 `.\tools\Build-Release.ps1 -Version x.y.z`로 만듭니다. Python으로 만든 이전 버전과 Linux 지원은 [커밋 3cfc532](https://github.com/Mangom72/GFN_Flow/tree/3cfc5320eeb8e6639d87b39205c36c24a5b875e4)까지의 기록에 남아 있습니다.

버그 제보와 제안은 [이슈](https://github.com/Mangom72/GFN_Flow/issues)로 받습니다.

## 라이선스

[MIT 라이선스](LICENSE)로 배포합니다. 포함된 글꼴과 구성 요소는 [타사 구성 요소 안내](THIRD_PARTY_NOTICES.md)를 참고하십시오. GFN Flow는 NVIDIA와 관련이 없는 개인 프로젝트입니다.
