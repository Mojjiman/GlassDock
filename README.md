
<p align="center"><img src="assets/icon.png" width="128" alt="GlassDock 아이콘"></p>

<h1 align="center">GlassDock</h1>

<p align="center">Windows 11 작업 표시줄을, 유리로.</p>

<p align="center">
  <a href="https://github.com/Mojjiman/GlassDock/releases/latest"><b>⬇ 다운로드 (최신 버전)</b></a>
</p>

[![GlassDock 미리보기](assets/preview.webp)](https://github.com/Mojjiman/GlassDock/releases/download/v0.2.0/GlassDock-intro.mp4)

<p align="center">▶ 그림을 누르면 1분 2초짜리 전체 소개 영상(1080p 60fps, 소리 포함)이 열려요.</p>


GlassDock은 Windows 11의 작업 표시줄을 숨기고, 그 자리에 뒤 배경이 유리처럼 비치는 도크를 띄우는 프로그램이에요. Rust로 만들어서 가벼워요. 받는 파일은 1MB, 메모리는 35MB쯤 써요.

## 기능

**Liquid Glass**: 도크가 뒤의 바탕화면을 실시간으로 굴절시키고, 가장자리에서는 빛이 갈라져요. 창이 도크 뒤로 오면 흐린 유리로 바뀌었다가 창이 비키면 다시 돌아와요.

![Liquid Glass](assets/liquid-glass.jpg)

**자동 숨기기**: 안 쓸 때는 화면 밖으로 숨어 있다가, 포인터를 가장자리에 대거나 Win 키를 누르면 올라와요.

**어느 가장자리든**: 아래, 왼쪽, 위, 오른쪽 어디에나 붙일 수 있고, 세로로 붙이면 방향에 맞춰 세로로 펼쳐져요.

![네 방향](assets/edges.jpg)

**위젯**: CPU·메모리, 네트워크, AI 사용량(Claude·Codex), 지금 재생, 볼륨, 마우스 배터리, 시계 같은 위젯을 도크 안에 원하는 대로 넣어요.

![위젯](assets/widgets.jpg)

**지금 재생**: 재생 위젯을 누르면 큰 앨범 아트, 재생 바, 그 앱만의 볼륨 슬라이더가 열려요.

![지금 재생](assets/now-playing.jpg)

그 밖에 앱 묶음(폴더처럼 여러 앱을 한 칸에), 폴더 스택, 아이콘 확대, Win+1~0 단축키, 알림 배지, 최대화한 창 아래를 채우는 유리 띠도 있어요.

## 설치

1. [Releases](https://github.com/Mojjiman/GlassDock/releases/latest)에서 `GlassDock-<버전>-win-x64.zip`을 받아요.
2. 원하는 폴더에 압축을 풀고 `GlassDock.exe`를 실행해요. 다른 걸 따로 설치할 필요는 없어요.
3. **"Windows의 PC 보호"** 창이 뜨면 **[추가 정보] → [실행]**을 눌러요. 코드 서명이 없는 개인 프로그램이라 처음에 한 번 나오는 경고예요.

- **필요한 것:** Windows 11 (64비트)
- **설정 위치:** `%APPDATA%\GlassDock`
- **사용법·끄기·지우기:** zip 안의 `README.txt`에 자세히 적어 뒀어요.

## 끄기와 문제 해결

- **끄기:** 도크 빈 곳을 오른쪽 클릭 → [GlassDock 설정] → 맨 아래 [GlassDock 종료]를 누르면 원래 작업 표시줄이 돌아와요.
- **작업 표시줄이 안 돌아올 때:** 보통은 자동으로 복구돼요. 그래도 안 되면 GlassDock이 있는 폴더에서 `GlassDock.exe --restore-taskbar`를 실행하거나, 로그아웃했다가 다시 로그인해요.

## 소스코드로 직접 고치기

이 저장소에 소스코드도 같이 있어요. Rust로 만들었고 `rust\` 폴더에 있어요.

- **필요한 것:** Windows 11 (64비트), [Rust](https://rustup.rs) 1.100 이상. Visual Studio는 없어도 돼요.
- **설계 문서:** [`rust/README.md`](rust/README.md)에 구조가, [`docs/design.md`](docs/design.md)에 동작이 정리돼 있어요(둘 다 영어). Claude 같은 AI한테 고쳐 달라고 할 때 이 문서들을 먼저 읽게 하면 좋아요.
- **먼저 끄기:** GlassDock은 한 번에 하나만 켜져요. 고친 걸 실행하기 전에 쓰던 GlassDock을 꺼 주세요.

```powershell
# 처음 한 번만
rustup toolchain install stable-x86_64-pc-windows-gnu

# 빌드 (rust\target\release\glassdock.exe 가 생겨요)
cd rust
cargo +stable-x86_64-pc-windows-gnu build --release
```

- 이렇게 만든 exe는 스스로 업데이트하거나 컴퓨터를 켤 때 자동으로 실행되지 않아요. 그 기능까지 넣으려면 빌드하기 전에 `$env:GLASSDOCK_PUBLISHED = "1"`을 실행하세요. 대신 새 버전으로 업데이트하면 직접 고친 내용이 사라져요.
