# Getting Started

Orrery를 처음 쓰는 사람을 위한 안내입니다. 순서대로 따라가면 코드로 첫 게임을 돌려 보고, 에디터로 프로젝트를 만들어 실행하고, 윈도우용 게임 폴더로 내보내기까지 합니다. 명령은 모두 저장소 최상위 폴더에서 실행합니다.

> **코드로 게임을 만들어 보고 싶다면 [튜토리얼: 별 줍기](tutorial/README.md)를 먼저 따라 하세요.** 빈 프로젝트에서 시작해 창 띄우기, 혼자 하기, 한 화면 2인, 서버 2창, 재접속까지 5단계로 작은 게임 하나를 만듭니다. 이 문서는 준비(1절), 시뮬레이션 규칙(3절), 에디터와 내보내기(4절 이후)를 다룹니다. 튜토리얼도 1절의 준비가 필요합니다.

1. [준비](#1-준비)
2. [코드로 첫 게임 돌려 보기](#2-코드로-첫-게임-돌려-보기)
3. [시뮬레이션 규칙](#3-시뮬레이션-규칙)
4. [에디터 빌드와 실행](#4-에디터-빌드와-실행)
5. [내 프로젝트 만들고 실행하기](#5-내-프로젝트-만들고-실행하기)
6. [내보내기](#6-내보내기)
7. [AI 에이전트 연결](#7-ai-에이전트-연결)
8. [문제 해결](#8-문제-해결)
9. [다음에 읽을 문서](#9-다음에-읽을-문서)

## Orrery가 다른 엔진과 다른 점

- 게임 상태가 결정론적입니다. 같은 시드와 같은 입력이면 어느 컴퓨터에서 돌려도 매 틱의 체크섬이 같습니다. 그래서 롤백 넷코드, 리플레이, 되감기가 엔진 기본 기능입니다.
- 시뮬레이션 수치는 부동소수점 대신 고정소수점 `FP`(Q48.16)를 씁니다.
- 화면(뷰)은 시뮬레이션을 읽기만 합니다. 시뮬레이션을 바꾸는 길은 입력(Input)과 명령(Command)뿐입니다.
- 실행 중인 에디터에 AI 에이전트가 `orr` 명령 도구로 붙어 씬을 읽고 고칠 수 있습니다.

## 1. 준비

| 항목 | 내용 |
|---|---|
| Rust | 안정 버전 1.95 이상. [rustup](https://rustup.rs)으로 설치하고 `rustup update`로 올립니다. 시뮬레이션 코어 크레이트만 쓸 때는 1.85 이상이면 됩니다. |
| 윈도우 C++ 도구 | Rust의 기본 윈도우 대상(`x86_64-pc-windows-msvc`)은 Visual Studio Build Tools의 "C++를 사용한 데스크톱 개발" 구성이 필요합니다. rustup 설치 중에 안내가 나옵니다. |
| 그래픽 | Vulkan 또는 DirectX 12를 지원하는 그래픽 카드. 에디터와 게임 창에 필요하고, 2절의 첫 예제에는 필요 없습니다. |
| 편집기 | 아무거나 됩니다. VS Code를 쓰면 rust-analyzer 확장을 권합니다. |

확인:

```powershell
rustc --version
cargo --version
```

## 2. 코드로 첫 게임 돌려 보기

창이 없는 가장 작은 게임입니다. 공 하나가 떨어지고 튀어 오릅니다. 처음 빌드는 1분 안쪽입니다.

```powershell
cargo run -p orr_sim --example hello
```

출력:

```text
tick  30  height 5.75096  bounces 1  checksum 84634cbbdca51ae5
tick  60  height 3.61954  bounces 2  checksum 023e97e9ec7aa6be
tick  90  height 3.04701  bounces 3  checksum 1c40402c21c9176a
tick 120  height 0.72639  bounces 5  checksum 51c87dd35659c3ef
tick 150  height 0.58195  bounces 7  checksum bee66d413020d9d3
tick 180  height 0.34305  bounces 10  checksum 385a5a45d30d3a84
rolled back to tick 60 and replayed: same checksum
a fresh run with seed 7: same checksum
```

체크섬 값은 어느 컴퓨터에서 실행해도 위와 같습니다. 마지막 두 줄은 이 엔진의 핵심 성질을 보여 줍니다. 60틱의 스냅숏으로 되돌린 뒤 다시 돌려도, 처음부터 새로 돌려도 180틱의 상태가 비트 단위로 같습니다.

코드는 [crates/orr_sim/examples/hello.rs](../crates/orr_sim/examples/hello.rs) 한 파일, 100줄 남짓입니다. 구성 요소는 다섯 가지입니다.

### 컴포넌트

엔티티에 붙는 데이터입니다. `#[repr(C)]`와 `bytemuck::Pod`인 평범한 구조체여야 합니다. 힙 포인터(`Vec`, `String`, `Box`)와 패딩은 쓸 수 없습니다. 상태 전체를 바이트로 복사해 스냅숏과 체크섬을 만들기 때문입니다.

```rust
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Ball {
    height: FP,
    speed: FP,
}
```

엔티티마다 하나씩이 아니라 게임 전체에 하나만 있는 값은 싱글턴으로 등록합니다. 예제의 `Bounces`가 싱글턴입니다.

### Game

게임 하나를 정의하는 트레이트입니다. 네 가지 연관 타입과 세 가지 함수로 이루어집니다.

```rust
impl Game for Hello {
    type Input = u32;    // 플레이어마다 매 틱 들어오는 입력
    type Command = ();   // 구매, 건설 같은 일회성 명령. 없으면 ()
    type Event = ();     // 시뮬레이션이 화면 쪽에 알리는 사건. 없으면 ()
    type Config = ();    // setup에 넘기는 시작 설정

    fn register(builder: &mut ComponentRegistryBuilder) { /* 컴포넌트와 싱글턴 등록 */ }
    fn setup(frame: &mut Frame, _config: &()) { /* 첫 틱 전의 상태 */ }
    fn systems() -> Vec<Box<dyn System<Self>>> { fn_systems![fall, bounce] }
}
```

### 시스템

매 틱 정해진 순서대로 실행되는 함수입니다. `SimContext`로 프레임(게임 상태), 이번 틱의 입력, 결정론 난수(`ctx.rng()`), 생성·삭제 예약(`ctx.commands()`), 이벤트 보내기(`ctx.emit`)에 접근합니다.

```rust
fn fall(ctx: &mut SimContext<Hello>) {
    for (_, (ball,)) in ctx.frame.query::<(&mut Ball,)>() {
        ball.speed -= GRAVITY;
        ball.height += ball.speed;
    }
}
```

`fn_systems![fall, bounce]`는 평범한 함수들을 배열 순서대로 실행하는 시스템 목록으로 만듭니다. 함수 이름이 그대로 시스템 이름이 되어 [시간 재기](#느린-곳-찾기)에 나옵니다. 상태를 가진 시스템이 필요하면 구조체에 `System` 트레이트를 구현합니다.

### Simulation

`Frame` 하나를 가지고 한 틱씩 앞으로 돌립니다.

```rust
let mut sim = Simulation::<Hello>::new((), TICK_RATE, SEED);
sim.step(&TickInputs::new(sim.tick() + 1, 1)); // 플레이어 1명, 입력 없음
let snapshot = sim.frame().clone();             // 스냅숏
sim.restore(&snapshot);                         // 되돌리기
sim.checksum();                                 // 상태 전체의 체크섬
```

한 틱이 처리되는 순서는 다음과 같습니다.

```mermaid
flowchart LR
    I[TickInputs] --> S1[시스템 1]
    S1 --> C1[예약된 생성·삭제 적용]
    C1 --> S2[시스템 2]
    S2 --> C2[예약된 생성·삭제 적용]
    C2 --> F[다음 틱의 Frame]
    F --> K[checksum]
```

실제 게임에서는 `Simulation`을 직접 돌리지 않습니다. `orr_session`이 입력 예측, 늦게 도착한 입력에 따른 롤백과 재시뮬레이션, 리플레이를 맡고, 에디터와 런타임이 그 위에서 돕니다. 엔진에 들어 있는 게임 규칙은 `crates/orr_games`에 있습니다. 예를 들어 `room_escape_game.rs`는 Room 탈출 게임 하나가 파일 하나입니다.

### 고쳐 보기

`GRAVITY`를 `fp!(0.1)`로 바꾸고 다시 실행하면 공이 더 빨리 멈춥니다. 체크섬도 바뀌지만, 롤백 후 재실행과 새 실행이 같은 값이라는 마지막 두 줄은 그대로 나옵니다.

## 3. 시뮬레이션 규칙

시뮬레이션 코드(`Game`, 컴포넌트, 시스템)는 다음 규칙을 지켜야 결정론이 유지됩니다. 뷰 코드에는 적용되지 않습니다.

| 하지 말 것 | 대신 쓸 것 | 이유 |
|---|---|---|
| `f32`, `f64` 계산 | `FP`, `FPVec2`, `FPVec3`, `fp!(1.5)` | 부동소수점 결과는 CPU와 컴파일러에 따라 달라질 수 있습니다. |
| `HashMap`, `HashSet` | `BTreeMap`, 정렬된 `Vec` | 순회 순서가 실행마다 다릅니다. |
| `Instant`, `SystemTime`, `rand` | `ctx.tick`, `ctx.rng()` | 벽시계와 외부 난수는 재실행 때 값이 다릅니다. `ctx.rng()`는 프레임 안에 저장되어 함께 롤백됩니다. |
| 상태에 `usize` | `u32`, `u64` | 32비트(wasm)와 64비트에서 크기가 다릅니다. |
| 컴포넌트에 `Vec`, `String` | 고정 크기 배열, 별도 엔티티, `FrameList` | 컴포넌트는 `Pod`여야 스냅숏을 바이트로 복사할 수 있습니다. |

엔진의 시뮬레이션 크레이트는 `clippy.toml`과 `#![deny(clippy::disallowed_types)]`, `#![deny(clippy::float_arithmetic)]`로 이 규칙을 컴파일 단계에서 막습니다. 내 게임 크레이트에도 같은 두 줄을 넣으면 실수를 `cargo clippy`가 잡아 줍니다.

## 4. 에디터 빌드와 실행

```powershell
cargo build-all
```

`build-all`은 `.cargo/config.toml`에 정의한 별칭으로, 에디터와 샘플 게임의 모든 기능을 켠 릴리스 빌드입니다. 처음에는 10분쯤 걸리고, 실행 파일이 `target\release\` 아래에 생깁니다.

```powershell
target\release\orr_editor.exe
```

기본 물리 씬이 열립니다.

![에디터 기본 화면](images/getting-started-editor.png)

| 위치 | 하는 일 |
|---|---|
| 왼쪽 Hierarchy | 개체 목록. 눌러서 고르고, `filter`로 이름을 찾습니다. |
| 가운데 뷰포트 | 개체를 눌러 고르고 끌어서 옮깁니다. |
| 오른쪽 Inspector | 고른 개체의 컴포넌트 값과 씬 전체의 싱글턴을 고칩니다. |
| 위쪽 Play · Pause · Step · Stop | `Play`는 지금 씬으로 시뮬레이션을 시작하고, `Step`은 한 틱만 진행하고, `Stop`은 편집 상태로 돌아갑니다. |
| 아래 Timeline · History | 실행한 틱을 되감아 보고, 편집 기록을 봅니다. `Ctrl+Z`로 되돌립니다. |
| 왼쪽 아래 `Unsaved: N` | 저장하지 않은 작업 수. 누르면 목록이 열립니다. |
| 오른쪽 아래 | 현재 상태의 체크섬과 그래픽 카드 이름 |

지금 어떤 상태인지는 화면의 같은 자리에서 읽을 수 있습니다.

| 알고 싶은 것 | 보이는 곳 |
|---|---|
| 무엇을 골랐나 | Hierarchy에서 강조된 줄, 그 아래 `N entities · M selected`, Inspector 맨 위의 이름과 종류(예: `Physics body · e_0000000e`) |
| 편집 중인가 실행 중인가 | 위쪽의 `EDIT`·`PLAY` 표시. Play 중에는 표시가 주황으로 채워지고 위쪽 막대에 주황 테두리가 생기며, Inspector 제목줄에 `PLAY · temporary edits`가 나옵니다. |
| Play 중에 값을 고치면 | Inspector 위의 `Play mode: edits here are temporary.` 안내대로 임시 디버그 편집입니다. 씬 파일은 바뀌지 않고 `Unsaved`도 늘지 않습니다. `Stop`을 누르면 씬을 고칠 수 있습니다. |
| 저장하지 않은 변경이 있나 | 위쪽의 `● Unsaved changes`, 창 제목 앞의 `*`, 왼쪽 아래 `Unsaved: N` |
| 값이 거부된 이유 | Inspector 맨 위의 빨간 테두리 `Not applied: …`. 필드는 이전 값을 유지하고, 다른 개체를 고르거나 올바른 값을 넣으면 사라집니다. 같은 문장이 왼쪽 아래 상태 줄에도 나옵니다. |
| 다음에 할 일 | 왼쪽 아래 상태 줄의 한 문장(예: `Unsaved · Ctrl+S saves, Ctrl+Z undoes`). 성공 메시지는 8초 뒤 이 문장으로 바뀝니다. 아무것도 고르지 않았을 때 Inspector가 `File > New Room project…`까지 알려 줍니다. |

창은 1024x640 아래로 줄어들지 않습니다. 한글 이름은 시스템 글꼴(윈도우는 맑은 고딕)로 그립니다. 글꼴을 찾지 못하면 빈 네모로 보일 수 있습니다.

다른 샘플 게임은 `--game`으로 엽니다.

```powershell
target\release\orr_editor.exe --game arena
target\release\orr_editor.exe --game yard3d
```

3D 씬(Yard3D)의 Hierarchy에서 `+ 3D Box`는 상자를 바로 넣고, `+ Shape` 메뉴는 Box, Sphere, Capsule, Floor (static), Wall (static)을 넣습니다. 새 물체는 3D 뷰 가운데가 가리키는 표면에 놓이고, 그 자리가 차 있으면 움직이는 물체는 위에, 바닥과 벽은 +X 옆에 놓입니다. 움직이는 물체를 고르면 Inspector에 `mass` 칸이 있고, 모양이나 크기를 바꾸면 관성(`inv_inertia`)도 따라 바뀝니다. 직접 고친 관성은 그대로 두고 모양과 맞지 않는다는 안내와 `Fix inertia` 단추를 보여 줍니다. 자세한 내용은 [editor-yard3d-authoring.md](editor-yard3d-authoring.md#add-a-body)에 있습니다.

## 5. 내 프로젝트 만들고 실행하기

Rust 코드로 만드는 게임은 `orr new <폴더>`로 시작합니다. 저장소 밖에 작은 2D 게임 프로젝트(`Cargo.toml`, `src/main.rs`, `src/tests.rs`, `scenes/level.scene.yaml`, `assets/player.png`, `assets/coin.png`, `assets/icon.png`, `assets/pickup.wav`, `.gitignore`, `README.md`, 엔진에서 복사한 `Cargo.lock`)를 만들며, 실행 중인 에디터는 필요 없습니다. 3D 게임은 `--template 3d`, 둘이 하는 2D 게임은 `--template coop`을 붙입니다(기본은 `2d`).

```powershell
target\release\orr.exe new C:\Games\my_game
cd C:\Games\my_game
cargo run --profile iterate
```

시작 배치는 `scenes/level.scene.yaml`에 있습니다. 창 아이콘은 `assets/icon.png`를 바꿉니다(정사각형 PNG, 1024×1024까지; 윈도우와 리눅스 X11의 제목 줄과 작업 표시줄에 나오고, 윈도우에서 `orr pack`으로 묶으면 탐색기가 보여 주는 실행 파일의 아이콘도 됩니다). 그 실행 파일의 속성(자세히 탭)에 나오는 버전은 `Cargo.toml`의 `version`이고, 제품 이름·회사·저작권은 `[package.metadata.orrery]`의 `title`·`company`·`copyright`에 적습니다(없으면 이름은 프로그램 이름이고 나머지는 비웁니다). 전에 만든 프로젝트는 `src/main.rs`의 `App`에 `.icon(data_file("assets/icon.png"))`를 더하면 됩니다. 게임이 죽으면 이유가 플레이어 컴퓨터의 `crash.txt`에 남습니다([app-saves-audio.md](app-saves-audio.md)의 "죽은 이유 남기기"). 게임을 남에게 주려면 `orr pack [<프로젝트 폴더>] [--out <폴더>]`를 씁니다. 윈도우에서는 C 런타임을 정적으로 넣어 릴리스로 빌드하고, 실행 파일과 `assets`·`scenes` 폴더, 라이선스 고지를 담은 새 폴더(기본 `dist\<이름>`)를 만듭니다. `licenses` 폴더에는 엔진, 게임에 들어간 크레이트, Rust 표준 라이브러리의 라이선스 글이 있고, 대부분 받는 사람에게 함께 주어야 하므로 지우지 않습니다. `assets`에 넣은 그림·소리·모델의 고지는 직접 넣습니다. 있는 폴더에는 쓰지 않습니다. 받는 사람은 실행 파일을 더블클릭합니다. 콘솔 창은 뜨지 않고, 시작에 실패하면 이유를 메시지 상자로 보여 줍니다(`cargo run`은 콘솔을 그대로 씁니다). 프로그램 안의 홈·cargo·프로젝트·엔진 폴더 경로는 바꿔 넣어서 사용자 이름이 남지 않습니다. 씬 파일이 있는 게임도 `--host`/`--connect`가 되며, 씬이 서로 다르면 접속이 거절됩니다. 게임이 실행 중에 읽는 파일은 `assets`나 `scenes`에 두고 `data_file`로 엽니다. 이전 `orr new`로 만든 프로젝트는 읽는 파일이 없어 그대로 묶입니다. 리눅스에서도 같은 명령을 씁니다. 받는 사람에게는 빌드한 컴퓨터와 같거나 더 새로운 glibc가 필요하고, 터미널 없이 켠 게임이 실패하면 `zenity`, `kdialog`, `notify-send` 중 설치된 것으로 이유를 보여 줍니다. 자세한 조건은 `orr help pack`에 있습니다.

```powershell
target\release\orr.exe pack C:\Games\my_game
```

세 템플릿 모두 P로 멈춥니다. 그 화면에서 R은 처음부터 다시 시작하고([설명](app-saves-audio.md#처음부터-다시-시작)), G는 전체 화면과 그림 품질(3D)을, V는 소리 크기를, C는 [키](app-saves-audio.md#키-바꾸기-화면)를 고르는 화면을 엽니다. 고른 값은 다음 실행에도 남습니다. 키보드 대신 게임패드(왼쪽 스틱이나 십자키, Start로 멈춤)로도 할 수 있습니다. 동전과 보석을 모으면 `assets/pickup.wav`가 납니다. 규칙이 이벤트를 보내고 창이 소리를 내는 방법은 [이벤트 소리](app-saves-audio.md#이벤트-소리)에 있습니다.

### 다음 레벨로 넘어가기

레벨마다 씬 파일을 하나씩 두고, 규칙이 다음 레벨로 넘어갑니다. 2D, 3D, 네트워크 게임에서 모두 됩니다.

```rust
use orr_sim::level; // 다른 `use` 옆에

// `Game::register` 안에: 레벨을 쓴다는 표시
level::register(builder);

// `systems`의 마지막 규칙: 동전을 다 모으면 다음 레벨
fn next_level(ctx: &mut SimContext<Collect>) {
    if ctx.frame.count::<Coin>() == 0 {
        let next = level::current(ctx.frame) + 1;
        if !level::enter(ctx.frame, next) {
            // 마지막 레벨이었다: 여기서 이긴 것을 기록한다
        }
    }
}

// `main`의 `App`에: 첫 레벨은 `scene`, 그다음 레벨들은 순서대로 `levels`
.scene(data_file("scenes/level.scene.yaml"), scene_types)
.levels([data_file("scenes/level2.scene.yaml"), data_file("scenes/level3.scene.yaml")])
```

- `level::enter(frame, 번호)`는 개체를 모두 없애고 그 레벨의 개체를 만듭니다. `scene`의 파일이 0번입니다. 없는 번호면 아무것도 바꾸지 않고 `false`를 돌려줍니다. 지금 번호를 주면 그 레벨을 처음부터 다시 합니다.
- **점수처럼 레벨을 넘어 남을 값은 싱글턴에 둡니다.** 개체에 붙은 값은 개체와 함께 사라집니다. `orr new` 2D 게임의 `Score`는 플레이어에 붙어 있으므로 그대로 두면 레벨마다 0이 됩니다. 씬 파일의 `singletons`에 적힌 값은 그 레벨에 들어갈 때 다시 쓰입니다.
- 플레이어를 데리고 가려면 `level::enter_keeping(ctx.frame, next, |frame, entity| frame.has::<Score>(entity))`를 씁니다. 이때 다음 레벨의 파일에는 플레이어를 넣지 않고, 자리는 규칙이 옮깁니다. 플레이어가 들어올 때 캐릭터를 만드는 게임(`on_player`)도 이것을 씁니다.
- 뷰에서는 `frame.level()`이 지금 번호, `frame.level_count()`가 레벨의 수입니다.
- 시험은 `RulesTest::<Collect>::new(LEVEL_1, scene_types, 1).levels(&[LEVEL_2, LEVEL_3])`로 시작합니다. 규칙이 레벨에 들어간 뒤의 `entity("이름")`은 그 레벨 파일의 개체를 줍니다. 같은 레벨을 다시 시작해도 개체는 새로 생기므로 이름으로 다시 찾습니다. 그 파일에 없는 이름은 앞 레벨의 개체라서, `enter_keeping`으로 데리고 온 플레이어도 이름으로 찾습니다.
- 레벨들은 게임 상태에 들어 있습니다. 그래서 저장, 기록, 늦게 들어온 플레이어가 같은 레벨을 이어 갑니다. 저장을 불러온 게임은 저장할 때의 레벨 파일을 계속 씁니다. 네트워크 게임은 모든 창의 레벨 파일이 같아야 하고, 다르면 접속이 거절됩니다.
- 난수는 이어집니다. `camera_delay`를 쓰면 카메라가 새 자리로 미끄러져 갑니다. 새 레벨을 어둠에서 서서히 보이게 하려면 아래의 [`Flash`](#맞거나-레벨이-바뀔-때-화면을-색으로-덮기)를 씁니다.

### 레벨마다 다른 음악 틀기

`App::music`이 게임의 상태를 보고 배경 음악을 고릅니다. 2D, 3D, 네트워크 게임에서 모두 됩니다. `orr new` 게임의 `main`에는 곡 하나를 늘 트는 줄이 들어 있으므로, 그 줄을 아래처럼 바꿉니다.

```rust
.sound_file("theme", data_file("assets/theme.ogg"))
.sound_file("cave", data_file("assets/cave.ogg"))
.music(|frame| Some(if frame.level() == 0 { "theme" } else { "cave" }))
```

- 고른 이름이 바뀌면 앞 곡이 1초에 걸쳐 작아지고 다음 곡이 커집니다. 다 넘어가기 전에 앞 곡으로 돌아가면 처음부터가 아니라 이어서 들립니다. 아무 곡도 없다가 시작하는 곡은 바로 제 크기로 들립니다.
- 이름이 그대로면 음악이 이어집니다. 일시정지, 다시 시작, 불러오기에서도 끊기지 않습니다. `None`을 돌려주면 조용해집니다.
- 레벨 말고 다른 것으로도 고릅니다. 예를 들어 보스가 나오면 `frame.count::<Boss>() > 0`을 봅니다. `frame`은 확정된 상태라서 네트워크 예측이 틀려도 음악이 흔들리지 않습니다.
- **곡마다 크기가 다르면** `.sound_volume("cave", 0.6)`으로 그 곡만 작게 틉니다. 1이 파일 그대로이고 0은 무음입니다. 더 크게는 못 하므로 큰 쪽을 줄입니다. 음악뿐 아니라 효과음에도 되고, 플레이어가 소리 설정에서 고른 음량과는 곱해집니다.
- 넘어가는 시간은 `.music_fade(3.0)`처럼 초로 정합니다(0~60). 0이면 바로 바뀝니다. 모든 곡과 시작 메뉴의 음악에 똑같이 적용됩니다.
- 소리 설정 화면의 음악 줄(`Bus::Music`)을 따릅니다. 등록하지 않은 이름이면 조용하고, 터미널에 그 이름을 알립니다.
- 시작 메뉴(`.start_menu(..)`)의 음악은 `.menu_music("title")`로 정합니다. 상대를 기다리는 화면에서도 나옵니다. 게임을 시작하거나 메뉴로 돌아오면 1초에 걸쳐 넘어가고, 게임과 같은 이름이면 끊기지 않고 이어집니다. 쓰지 않으면 메뉴는 조용합니다.
- 전에 만든 프로젝트는 `Hud`의 `on_start`를 지우고 위 줄을 넣습니다. 둘 다 두면 두 음악이 겹칩니다.

### 2D 게임에 내 그림 쓰기

2D 게임은 PNG 그림을 씁니다. `src/main.rs`의 `App`에 이름을 붙여 등록하고, 뷰의 `Look`에서 그 이름으로 그립니다.

```rust
App::<Collect>::new()
    .image_file("player", data_file("assets/player.png"))

// Look::extract에서
style: Style { shape: Shape::Picture(Picture::new("player")), size: 0.4, half_y: 0.0, color: [1.0; 4] }
```

- `size`는 폭의 절반, `half_y`는 높이의 절반입니다. `half_y`가 0이면 그림의 비율을 지킵니다. `color`는 그림에 곱하는 색이고, 흰색이면 그림 그대로입니다. 네 번째 값은 불투명도입니다.
- 한 장에 여러 동작을 나란히 그린 시트는 `.cell(열, 행, 번호)`로 한 칸을 고릅니다. 번호는 왼쪽에서 오른쪽, 위에서 아래로 세고 마지막 다음에는 처음으로 돌아갑니다. `.cell(8, 1, frame.tick() / 6)`은 6틱마다 다음 칸을 보여 줍니다. 게임을 멈추면 그림도 멈추고, 재생에서도 똑같이 움직입니다.
- `.flip_x(true)`는 좌우를 뒤집습니다. 엔티티가 돌면 그림도 돕니다.
- 도형과 그림은 뷰가 내보낸 순서와 상관없이 엔티티 번호 순서로 겹칩니다. 앞뒤를 직접 정하려면 아래의 `draw_order`를 씁니다. 바닥처럼 늘 뒤에 있는 그림은 `View2D::backdrop`에 넣습니다.
- **바닥과 벽에 그림을 반복해 깔려면** `.tile(폭)`을 붙입니다. 폭은 그림 하나의 너비(게임 세계의 단위)이고 비율을 지킵니다. 사각형의 왼쪽 위부터 깔리고 끝에서는 잘립니다. 벽은 `Look`에서 `half_y`도 정해야 합니다. 0이면 그림 하나의 비율이 됩니다.

  ```rust
  // View2D::backdrop에서: 가로 40, 세로 20인 잔디밭. `picture_quad`는 `orr_app`에서 가져옵니다.
  out.push(picture_quad([0.0, 0.0], [20.0, 10.0], Picture::new("grass").tile(1.0)));

  // Look::extract에서: 물리 벽. 벽이 길어도 벽돌은 늘어나지 않습니다.
  style: Style { shape: Shape::Picture(Picture::new("bricks").tile(1.0)), size: 반폭, half_y: 반높이, color: [1.0; 4] }
  ```

  시트의 한 칸도 깔립니다: `Picture::new("tileset").cell(8, 4, 5).tile(1.0)`. 옆 칸은 비치지 않습니다. 화면에 그리는 `picture`에서는 폭이 픽셀입니다.
- 그림은 줄이거나 늘릴 때 부드럽게 처리합니다. 작은 픽셀 그림을 또렷하게 보이려면 `App`에 `.pixel_art()`를 더합니다(모든 그림에 적용).
- 한 변은 2048픽셀까지입니다. 파일이 없거나 읽을 수 없으면 게임이 시작할 때 그림 이름과 파일을 알려 주고 멈춥니다. 등록하지 않은 이름을 그리면 자홍색 사각형이 나오고 터미널에 이름이 나옵니다.
- 파일 없이 실행 파일에 넣으려면 `.image_bytes("player", include_bytes!("player.png"))`를 씁니다.
- 화면에 붙는 하트나 아이콘은 아래의 `picture`로 그립니다. 3D 게임의 상자와 바닥에는 [아래](#3d-물체에-그림-입히기)의 `View3D::picture`로 입힙니다. 전에 만든 프로젝트에서도 위 줄을 더하면 됩니다.

### 글자로 그린 타일 레벨과 벽

벽과 바닥을 칸으로 나눈 2D 레벨은 `TileMap`에 글자로 그립니다. 규칙은 여기에 벽이 있는지 묻고 뷰는 이것을 그리므로, 보이는 벽과 막는 벽이 늘 같습니다. 아래는 `orr new` 2D 게임에 미로를 넣는 예입니다. `TileMap`은 `orr_sim`에서, `Tile`과 `TileLook`은 `orr_app`에서 가져옵니다.

```rust
const MAP: TileMap = TileMap::new(&[
    "##########",
    "#...#....#",
    "#.#...##.#",
    "#........#",
    "##########",
], FP::ONE); // 한 칸의 크기. 지도의 한가운데가 (0, 0)입니다

fn solid(tile: char) -> bool {
    tile == '#'
}

// 규칙 `move_player`에서: 벽에 닿으면 멈추고, 벽을 따라 미끄러집니다. 둘째 값은 캐릭터 크기의 절반입니다
let step = MAP.slide((pos.x, pos.y), (fp!(0.4), fp!(0.4)), (STEP.mul_int(dx), STEP.mul_int(dy)), solid);
(pos.x, pos.y) = (step.x, step.y);

// impl View2D for Look 안에서
fn tile_map(&self, _frame: FrameView<'_>) -> Option<TileMap> {
    Some(MAP)
}

fn tile(&self, _frame: FrameView<'_>, tile: Tile) -> Option<TileLook> {
    match tile.letter {
        '#' => Some(TileLook::picture(Picture::new("tileset").cell(8, 4, 5))), // 시트의 여섯째 칸
        '.' => Some(TileLook::color([0.2, 0.2, 0.25, 1.0])), // 그림이 없으면 색만
        _ => None, // `backdrop`이 보입니다
    }
}
```

- 글자의 뜻은 게임이 정합니다. 한 칸이 ASCII 글자 하나이고 모든 줄의 길이가 같아야 합니다. `const`로 쓰면 틀린 지도는 빌드할 때 오류가 납니다. 한 변은 1024칸까지입니다.
- `slide`는 아무리 빨리 움직여도 벽을 건너뛰지 않습니다. 돌려준 값의 `hit_x`, `hit_y`는 벽에 막혔는지를 알려 줍니다. 점프하는 게임은 아래로 움직였을 때의 `hit_y`가 땅에 선 것입니다. 지도 밖은 막혀 있지 않으므로 가장자리를 벽으로 두릅니다.
- `MAP.overlaps(자리, 반크기, solid)`는 벽과 겹치는지 묻습니다. 동전을 아무 데나 놓을 때 벽 속인지 확인하는 데 씁니다. `MAP.tile_at(x, y)`는 그 자리의 글자를 주고(가시, 물), `MAP.find('o')`는 그 글자가 있는 칸들의 가운데를 줍니다. `Game::setup`에서 동전을 놓을 때 씁니다. 씬 파일로 시작하는 게임은 `setup`을 부르지 않으므로 개체를 씬 파일에 둡니다.
- 이웃 칸을 보고 그림을 고를 수 있습니다. 위 칸이 비었을 때만 잔디를 그리려면 `tile.row.checked_sub(1).and_then(|row| MAP.tile(tile.column, row))`을 봅니다. 움직이는 물은 `cell`의 번호에 `frame.tick() / 8`을 씁니다.
- 타일은 `backdrop`보다 앞에, 모든 엔티티보다 뒤에 그립니다. 화면에 보이는 칸만 그리므로 지도가 커도 느려지지 않습니다.
- 레벨이 여러 개면 지도를 배열에 두고 규칙과 뷰에서 레벨 번호로 고릅니다.
- 하는 동안 부서지는 벽이나 열리는 문은 [부서지는 벽과 열리는 문](#부서지는-벽과-열리는-문)을 봅니다. 지도 자체는 게임 상태가 아니라 프로그램에 들어 있으므로 네트워크 게임은 모든 창이 같은 빌드여야 합니다. `orr_physics`의 물체도 막으려면 [벽에 물리 물체가 부딪치게 하기](#벽에-물리-물체가-부딪치게-하기)를 봅니다.

### 부서지는 벽과 열리는 문

`MAP.set_at(frame, x, y, 글자)`는 하는 동안 그 자리의 타일을 다른 글자로 바꿉니다. 바뀐 타일은 게임 상태에 들어가므로 저장, 기록, 네트워크 게임에서도 그대로입니다. 아래는 위의 미로에 금이 간 벽 `%`와 문 `D`를 넣는 예입니다. 금이 간 벽은 밀면 부서지고, 문은 동전을 다 모으면 열립니다. `register_tile_changes`는 `orr_sim`에서 가져오고, `open_doors`는 `systems`의 마지막에 넣습니다. 이 게임의 템플릿은 동전을 계속 만들므로 `spawn_coins`는 뺍니다.

```rust
// `Game::register` 안에: 타일을 바꾼다는 표시
register_tile_changes(builder);

fn solid(tile: char) -> bool {
    matches!(tile, '#' | '%' | 'D')
}

// 규칙 `move_player`에서
let map = MAP.now(ctx.frame); // 지금의 지도. 규칙마다 한 번 만들고, 물을 때는 `MAP` 대신 이것에 묻습니다
let mut pushed = Vec::new();
for (_, (pos, _)) in ctx.frame.query::<(&mut Pos, &Score)>() {
    let step = map.slide((pos.x, pos.y), (fp!(0.4), fp!(0.4)), (STEP.mul_int(dx), STEP.mul_int(dy)), solid);
    (pos.x, pos.y) = (step.x, step.y);
    if step.hit_x {
        pushed.push((pos.x + fp!(0.5).mul_int(dx), pos.y)); // 막힌 쪽 타일 안의 자리
    }
    if step.hit_y {
        pushed.push((pos.x, pos.y + fp!(0.5).mul_int(dy)));
    }
}
for (x, y) in pushed {
    if map.tile_at(x, y) == Some('%') {
        MAP.set_at(ctx.frame, x, y, '.'); // 벽이 부서집니다
    }
}

// 규칙 `open_doors`에서
if ctx.frame.count::<Coin>() == 0 {
    for (x, y) in MAP.find('D') {
        MAP.set_at(ctx.frame, x, y, '.'); // 문이 열립니다
    }
}
```

- 뷰는 고치지 않아도 됩니다. `tile`이 바뀐 글자를 받습니다.
- `MAP.now(frame)`에는 `slide`, `overlaps`, `tile_at`, `find`, `way_to`, `sees`가 모두 있어서, 적도 부서진 벽으로 지나갑니다. `MAP`에 직접 물으면 처음 그린 그대로 답합니다. 만든 뒤에 바꾼 타일은 들어 있지 않습니다.
- `set_at`은 전에 있던 글자를 돌려줍니다. 지도 밖이면 아무것도 바꾸지 않고 `None`입니다. 열과 행으로 바꾸려면 `set`을 씁니다. 처음 글자로 되돌리면 문이 다시 닫힙니다.
- 바뀐 타일 하나가 엔티티(`TileChange`) 하나입니다. 그래서 `level::enter`로 레벨에 들어가면 모두 처음대로 돌아갑니다. 한 번에 지도 하나만 바꿀 수 있습니다.
- `scene_types`에 `register_tile_changes_reflect(types);`를 더하면 `orr` 도구에서 바뀐 타일이 보입니다.
- 다른 타일이 글자를 보고 그림을 고른다면(잔디 위가 비었는지), `tile`에서 `MAP` 대신 `frame.tiles(&MAP)`에 묻습니다. 부를 때마다 지도를 복사하므로 그런 타일에서만 부릅니다.
- `orr_physics`의 벽은 저절로 바뀌지 않습니다. 벽 개체를 지우고 `let now = MAP.now(frame);`와 `spawn_tile_map(frame, &now, solid, Collider::new);`로 다시 만든 다음, 벽 위에서 잠든 물체가 떨어지도록 `orr_physics::wake_all(frame)`을 부릅니다.
- `MAP.now(frame)`은 지도를 복사합니다. 리눅스에서 40×30칸은 0.001ms, 200×200칸은 0.003ms, 1024×1024칸은 0.03ms였고, 바뀐 타일이 1,000개일 때 `set` 한 번은 0.0006ms였습니다. 엔티티마다 부르지 말고 규칙마다 한 번 부릅니다.

### 벽에 물리 물체가 부딪치게 하기

상자가 쌓이고 굴러떨어지는 2D 게임은 `orr_physics`를 씁니다. `spawn_tile_map`은 `TileMap`의 벽을 움직이지 않는 물리 물체로 만듭니다. `Cargo.toml`의 `orr_sim` 줄을 복사해 이름과 경로를 `orr_physics`로 바꾸고, 지도에 상자를 `o`로, 주인공을 `@`로 그립니다. `Hero`는 `Coin`처럼 만든 표시 컴포넌트입니다.

```rust
// impl Game 안에서. `register`에서는 `orr_physics::register(builder);`를 부릅니다
fn setup(frame: &mut Frame, _config: &()) {
    orr_physics::init(frame, PhysicsConfig::default()); // 중력은 아래로 10
    spawn_tile_map(frame, &MAP, solid, Collider::new); // 벽
    for (x, y) in MAP.find('o') {
        let shape = Shape::box_shape(fp!(0.45), fp!(0.45)); // 상자 크기의 절반
        spawn_body(frame, Body::new_dynamic(FPVec2::new(x, y), &shape, FP::ONE), Collider::new(shape));
    }
    for (x, y) in MAP.find('@') {
        let shape = Shape::box_shape(fp!(0.4), fp!(0.4));
        let body = Body::new_dynamic(FPVec2::new(x, y), &shape, FP::ONE).with_fixed_rotation(); // 넘어지지 않습니다
        let hero = spawn_body(frame, body, Collider::new(shape).with_friction(FP::ZERO)); // 벽에 매달리지 않습니다
        frame.add(hero, Hero { _unused: 0 });
    }
}

fn systems() -> Vec<Box<dyn System<Self>>> {
    let mut systems = fn_systems![move_hero];
    systems.push(Box::new(PhysicsSystem::new(|_| ()))); // 물체를 옮기고 벽에 막습니다. 게임의 `Event`가 `()`일 때
    systems
}

// 속도만 정하면 물리가 옮깁니다
fn move_hero(ctx: &mut SimContext<Jumper>) {
    let input = *ctx.inputs.input(PlayerSlot(0));
    let heroes: Vec<_> = ctx.frame.query::<(&Hero, &Body)>().map(|(entity, (_, body))| (entity, body.pos)).collect();
    for (entity, at) in heroes {
        // 발밑으로 짧은 선을 쏘아 땅에 섰는지 봅니다
        let (feet, down) = (at - FPVec2::new(FP::ZERO, fp!(0.41)), FPVec2::new(FP::ZERO, -FP::ONE));
        let grounded = raycast(ctx.frame, feet, down, fp!(0.05), QueryFilter::default()).is_some();
        let body = ctx.frame.get_mut::<Body>(entity).unwrap();
        body.vel.x = fp!(5).mul_int(input.dx.clamp(-1, 1));
        if input.jump != 0 && grounded {
            body.vel.y = fp!(7);
        }
    }
}
```

- 뷰는 `Pos` 대신 `frame.iter::<Body>()`의 `pos`와 `angle`로 그립니다. 벽도 `Body`이므로 `body.kind != BODY_DYNAMIC`이면 건너뜁니다. 벽은 위의 `tile`이 그립니다.
- 벽은 칸마다 하나가 아니라 큰 상자 몇 개가 됩니다. 물체가 바닥을 달리거나 벽을 타고 내려갈 때 칸 사이에 걸리지 않습니다.
- 벽의 마찰이나 층은 `|shape| Collider::new(shape).with_friction(fp!(0.1))`처럼 정합니다. 얼음과 돌처럼 성질이 다른 벽은 `solid`를 다르게 주어 두 번 부릅니다. 두 종류가 맞닿은 곳에서는 물체가 걸릴 수 있습니다.
- `spawn_tile_map`은 만든 개체들을 돌려줍니다. 레벨이나 [타일](#부서지는-벽과-열리는-문)을 바꿀 때는 그 개체들을 지우고 새 지도로 다시 부릅니다. 나중에 지우려면 만들 때 표시 컴포넌트를 붙여 둡니다.
- 한 칸은 1/8 이상이고 지도는 가로와 세로 2000 이하여야 합니다. 벽의 바깥 모서리 가운데 일부는 0.05만큼 비어 있습니다. 낭떠러지 끝에 빠르게 내려앉는 순간에는 옆으로 가던 속도를 한 틱 잃을 수 있습니다. 위의 `move_hero`처럼 매 틱 속도를 정하면 바로 돌아옵니다. 물체가 한 틱에 한 칸 넘게 움직이면(크기 1인 칸에서 초속 60) 벽을 뚫을 수 있습니다.
- 벽이 들쭉날쭉할수록 물체가 늘고, 매 틱의 물리가 모든 벽을 훑습니다. 칸의 30%를 아무렇게나 벽으로 채우고 상자 50개를 넣으면 리눅스에서 40×30칸은 벽 257개에 한 틱 0.04ms, 200×200칸은 벽 8,688개에 한 틱 3ms였습니다. 평범한 방은 벽이 몇 개뿐입니다.
- 씬 파일로 시작하는 게임은 `setup`을 부르지 않습니다. 대신 `PhysicsSystem` 앞의 규칙에서 `if ctx.tick == 1 { .. }` 안에 `init`과 `spawn_tile_map`을 `ctx.frame`으로 부릅니다.

### 적이 벽을 돌아 쫓아오게 하기

`MAP.way_to(자리, solid)`는 `TileMap`의 모든 칸에서 그 자리까지 가는 길을 찾고, `step`은 적을 그 길로 한 틱만큼 옮깁니다. 아래는 위의 미로에 적을 넣는 예입니다. `Enemy`는 `Coin`처럼 만들어 `register`와 `scene_types`에 등록하고, `chase`를 `systems`의 `move_player` 뒤에 넣습니다.

```rust
fn chase(ctx: &mut SimContext<Collect>) {
    let player = ctx.frame.query::<(&Pos, &Score)>().map(|(_, (pos, _))| (pos.x, pos.y)).next();
    let Some(player) = player else { return };
    let way = MAP.way_to(player, solid); // 한 틱에 한 번 만들어 모든 적이 함께 씁니다
    for (_, (pos, _)) in ctx.frame.query::<(&mut Pos, &Enemy)>() {
        let at = (pos.x, pos.y);
        if way.tiles(at).is_some_and(|tiles| tiles <= 12) { // 길이 12칸 안일 때만
            // 둘째 값은 적 크기의 절반, 셋째 값은 한 틱에 가는 거리입니다
            (pos.x, pos.y) = way.step(at, (fp!(0.4), fp!(0.4)), fp!(0.05)).unwrap_or(at);
        }
    }
}
```

- 적은 곧게 갈 수 있으면 곧게 가고, 모서리를 돌아가며, 벽에 들어가지 않습니다. 목표에 닿으면 그 자리에 섭니다. 길이 없으면 `step`과 `tiles`가 `None`을 돌려줍니다.
- `tiles`는 직선거리가 아니라 길의 길이를 칸으로 셉니다. 벽 바로 너머의 적은 멀리 있는 것으로 나옵니다.
- **`MAP.sees(적, 플레이어, solid)`** 는 둘 사이에 벽이 없는지 알려 줍니다. 보일 때만 쏘거나 쫓는 적에 씁니다.
- `solid`를 다르게 주면 길도 달라집니다. 물을 피하는 적은 `|tile| tile == '#' || tile == '~'`를, 물 위를 나는 적은 벽만 줍니다. 그때는 `way_to`를 따로 부릅니다.
- 적의 크기는 한 칸 이하여야 합니다. 더 크면 좁은 길에서 멈춥니다.
- 위, 아래, 왼쪽, 오른쪽으로 자유롭게 움직이는 게임의 길입니다. 점프와 중력이 있는 게임의 길은 찾지 못합니다. 적끼리는 서로 피하지 않아 겹칠 수 있고, 엔티티로 만든 벽은 모릅니다. 부서지거나 열리는 [타일](#부서지는-벽과-열리는-문)은 `MAP.now(ctx.frame)`의 `way_to`가 압니다.
- `way_to`는 지도의 모든 칸을 봅니다. 리눅스에서 40×30칸은 0.007ms, 200×200칸은 0.25ms, 1024×1024칸은 7ms였습니다. 적 하나의 `step`은 0.0014ms였습니다. 아주 큰 지도에서는 목표마다 매 틱 부르지 않습니다.

### 3D 물체에 그림 입히기

3D 게임은 상자, 바닥, 구, 캡슐에 PNG 그림을 입힙니다. `App`에 `.image_file("crate", data_file("assets/crate.png"))`처럼 등록하고, 뷰의 `picture`에서 엔티티마다 그림을 고릅니다. 아래는 `orr new --template 3d` 게임의 `Look`에 넣는 예입니다. `Picture3`는 `orr_app`에서 가져옵니다.

```rust
// impl View3D for Look 안에서
fn picture(&self, frame: FrameView<'_>, item: &RenderItem3) -> Option<Picture3> {
    let (body, collider) = (frame.get::<Body>(item.entity)?, frame.get::<Collider>(item.entity)?);
    match collider.layer {
        PLAYER_LAYER => Some(Picture3::new("ball")),
        GEM_LAYER => None, // 전처럼 색만
        _ if body.kind != BODY_STATIC => Some(Picture3::new("crate")),
        _ if body.pos.y < FP::ZERO => Some(Picture3::new("tiles").tile(2.0)), // 바닥: 그림 하나가 2단위
        _ => Some(Picture3::new("bricks").tile(1.2)),
    }
}
```

- 상자는 여섯 면마다 그림 전체가 똑바로 나옵니다. 윗면과 바닥에서는 그림의 위쪽이 뒤(-z)입니다. 면이 정사각형이 아니면 그림이 늘어납니다.
- `.tile(폭)`은 그림을 반복합니다. 폭은 그림 하나의 너비(게임 세계의 단위)이고 비율을 지킵니다. 면의 왼쪽 위부터 깔립니다.
- **시트의 한 칸만 입히려면** 2D처럼 `.cell(열, 행, 번호)`를 붙입니다. `Picture3::new("blocks").cell(8, 4, 5)`는 블록 그림을 모은 시트의 여섯째 칸이고, `.cell(4, 1, frame.tick() / 8)`은 8틱마다 다음 칸으로 바뀌어 물이나 화면처럼 움직입니다. `.tile(폭)`과 함께 쓰면 그 칸이 반복됩니다. 한 칸의 변이 16, 32, 64처럼 2의 거듭제곱 픽셀이면 멀리서도 옆 칸이 비치지 않습니다.
- 구와 캡슐은 그림이 한 바퀴를 두릅니다. 가운데가 앞(+z)입니다. 지구본처럼 가로가 세로의 두 배인 그림이 구에 맞습니다.
- 투명한 곳에는 물체의 색(`Style3`)이 보입니다. `.tint([빨강, 초록, 파랑])`은 그림에 색을 곱합니다. 빛과 그림자, 거칠기는 물체의 것을 그대로 씁니다.
- 볼록 다면체(`Shape3::Hull`)와 모델로 그리는 엔티티에는 나오지 않습니다. 에디터의 뷰포트에도 나오지 않습니다.
- `.pixel_art()`, 그림의 크기 한도, 없는 이름의 자홍색은 2D와 같습니다.

### 화면에 하트와 아이콘 그리기

`ctx.draw().picture(자리, 그림, 색)`은 PNG 그림을 창의 픽셀 자리에 그립니다. 2D와 3D 게임에서 모두 됩니다. `App`에 `.image_file("heart", data_file("assets/heart.png"))`로 등록하고 뷰에서 매 프레임 부릅니다.

```rust
// SceneView::on_update에서. heart.png에는 찬 하트와 빈 하트가 나란히 있습니다.
let side = 32.0 * ctx.ui_scale();
for i in 0..3 {
    let heart = Picture::new("heart").cell(2, 1, u64::from(i >= lives));
    ctx.draw().picture(ScreenRect::new(side * (0.5 + 1.25 * i as f32), side * 0.5, side, side), heart, [1.0; 4]);
}
```

- 자리는 왼쪽 위 모서리에서 잰 픽셀입니다. 높이를 0으로 주면 그림의 비율을 지킵니다. 색, `cell`, `flip_x`, `.pixel_art()`는 위와 같습니다.
- `panel`과는 부른 순서대로 겹칩니다. `label`보다 위에, 모든 화면 글자보다 아래에 그립니다.
- 창 모서리나 가운데에 놓으려면 `ctx.draw().screen_rect().anchored(Anchor::TopRight, 폭, 높이, [-16.0, 16.0])`으로 자리를 얻습니다.

### 2D에서 무엇이 앞에 보일지 정하기

겹친 엔티티 중 무엇을 앞에 그릴지는 뷰의 `draw_order`가 정합니다. 값이 큰 것이 앞에 나옵니다. 아래는 플레이어를 늘 앞에 둡니다.

```rust
// impl View2D for Look 안에서
fn draw_order(&self, frame: FrameView<'_>, item: &RenderItem) -> f32 {
    if frame.has::<Score>(item.entity) { 1.0 } else { 0.0 }
}
```

- 위에서 내려다보는 게임은 `-item.transform.pos.y`를 돌려줍니다. 화면 아래쪽에 있는 것이 앞에 나와, 캐릭터가 나무 뒤로 지나가면 가려지고 앞으로 지나가면 나무를 가립니다. 자리는 엔티티의 가운데이므로, 키가 다른 그림은 발 높이로 맞춥니다: `-(item.transform.pos.y - 높이의_절반)`.
- 값이 같으면 엔티티 번호 순서입니다. 쓰지 않으면 모두 0이라 전과 같습니다.
- `backdrop`은 늘 맨 뒤에, 효과와 글자는 늘 앞에 있습니다. 화면에만 영향을 주고 게임 상태는 바꾸지 않습니다. 3D는 거리로 앞뒤가 정해지므로 필요 없습니다.

### 2D 카메라가 캐릭터를 따라가게 하기

화면보다 넓은 2D 게임은 뷰의 `follow_camera`에서 카메라의 자리를 정합니다. `drawn`에는 이번 그림에 그릴 엔티티들이 틱 사이를 부드럽게 이은 자리로 들어 있습니다.

```rust
impl View2D for Look {
    // 따라갈 플레이어가 없을 때 쓰는 카메라
    fn camera(&self, _frame: FrameView<'_>) -> Camera {
        Camera::new([0.0, 0.0], 5.5)
    }

    fn follow_camera(&self, frame: FrameView<'_>, drawn: &[RenderItem]) -> Camera {
        let player = frame.iter::<Score>().next().map(|(entity, _)| entity);
        match drawn.iter().find(|item| Some(item.entity) == player) {
            Some(item) => Camera::new([item.transform.pos.x, item.transform.pos.y], 5.5),
            None => self.camera(frame),
        }
    }
}
```

- `camera`에서 프레임의 `Pos`를 읽어 따라가면 카메라는 틱마다 한 번만 움직이는데 캐릭터는 그 사이에도 움직여서, 화면 속 캐릭터가 떨립니다. 따라가는 카메라는 `follow_camera`에 씁니다.
- 레벨 밖을 보여 주지 않으려면 같은 `impl`에 `camera_bounds`를 더합니다. 값은 `[[왼쪽, 아래], [오른쪽, 위]]`입니다. 창이 넓든 좁든 카메라가 레벨 끝에서 멈춥니다. 창에 레벨보다 넓은 곳이 보이면 레벨을 가운데에 둡니다. 확대는 바꾸지 않습니다.

  ```rust
  fn camera_bounds(&self, _frame: FrameView<'_>) -> Option<[[f32; 2]; 2]> {
      Some([[-20.0, -10.0], [20.0, 10.0]]) // 가로 40, 세로 20인 레벨
  }
  ```

  끝이 없는 쪽은 `f32::INFINITY`(왼쪽과 아래는 `f32::NEG_INFINITY`)로 둡니다.
- 카메라가 조금 늦게 부드럽게 따라오게 하려면 `camera_delay`를 더합니다. 값은 늦는 시간(초)이고 0.1~0.3이 보통입니다. 캐릭터가 출발하면 카메라가 천천히 따라나서고, 멈추면 부드럽게 멈춥니다.

  ```rust
  fn camera_delay(&self, _frame: FrameView<'_>) -> f32 {
      0.15
  }
  ```

  늦는 것은 자리뿐이고 확대는 바로 바뀝니다. 처음, 다시 시작, 불러오기에서는 늦지 않고 바로 그 자리에서 시작합니다. 캐릭터가 멀리 순간이동하면 카메라가 그곳까지 미끄러져 가므로, 그때 바로 옮기려면 그 프레임에 0을 돌려줍니다.
- 이름표, 효과, 마우스 자리는 이 카메라를 그대로 씁니다.
- 3D의 `View3D::follow_camera`와 `View3D::camera_delay`도 같습니다. 3D 템플릿이 공을 `follow_camera`로 따라갑니다. 3D에서 늦는 것은 카메라가 바라보는 점(`target`)이고 눈은 같은 만큼 함께 움직이므로, 거리와 방향은 늦지 않습니다. `camera_bounds`는 2D에만 있습니다.

### 줍고 부딪칠 때 효과 내기

`Burst`는 한곳에서 흩어지며 작아지다 사라지는 점들입니다. 2D와 3D에서 모두 됩니다. 규칙이 내보내는 이벤트에 자리를 넣고, `App`에서 이벤트를 효과로 바꿉니다.

```rust
.on_event_burst(|picked: &Picked| Some(Burst::flat([fp_to_f32(picked.at.x), fp_to_f32(picked.at.y)], [1.0, 0.85, 0.25])))
```

- 2D는 `Burst::flat([x, y], 색)`, 3D는 `Burst::new([x, y, z], 색)`입니다. 뒤에 `.count(24)`(점의 수, 256까지), `.size(0.12)`(반지름), `.speed(3.0)`, `.seconds(0.5)`, `.push([0.0, 3.0, 0.0])`(모든 점에 더하는 속도), `.gravity(9.8)`을 붙입니다. `None`을 돌려주면 그 이벤트는 효과가 없습니다.
- 네트워크 게임에서는 예측한 순간 바로 나오고, 예측이 틀렸으면 저절로 사라집니다. 일시정지하면 멈추고, 다시 시작하거나 저장을 불러오면 지워집니다.
- 이벤트가 아닌 때에는 뷰에서 `ctx.burst(..)`를 한 번 부릅니다.
- 효과는 화면에만 있습니다. 게임 상태, 저장, 기록은 달라지지 않습니다. 화면에 한꺼번에 2,048개까지 있고, 넘으면 오래된 것부터 지웁니다. 점은 둥근 모양뿐이고, 3D에서는 투명해지지 않고 작아지기만 합니다.

`orr new`의 세 게임이 이것을 씁니다. 전에 만든 프로젝트에서는 `Picked`에 자리를 넣고 위의 줄을 더합니다.

3D 템플릿은 방향키나 W A S D로 공을 굴려 상자를 밀고 보석 다섯 개를 모으는 3D 물리 게임입니다. 카메라는 공을 따라갑니다. F10은 약한 그래픽을 위해 그림을 단순하게 바꿉니다([그림 품질](app-saves-audio.md#그림-품질)).

```powershell
target\release\orr.exe new C:\Games\my_3d_game --template 3d
```

협동 템플릿(`coop`)은 둘이 동전을 모아 함께 30점을 채우는 게임입니다. 초록색 큰 동전은 둘이 같이 닿아야 얻습니다. 실행하면 시작 메뉴가 나옵니다. `PLAY ON THIS COMPUTER`는 한 화면에서 W A S D와 방향키(또는 게임패드)로 둘이 하고, `HOST A NETWORK GAME`과 `JOIN A NETWORK GAME`은 창마다 한 명씩 합니다. 상대의 접속 화면에는 같은 네트워크에서 열린 게임이 나오므로 골라서 들어가고, 나오지 않으면 호스트의 창에 보이는 주소를 입력합니다. 호스트의 창에서 Ctrl+C로 주소를 복사해 메신저로 보내고, 상대는 Ctrl+V로 붙여 넣어도 됩니다. 묶은 게임도 같습니다. 게임 중에 Escape를 누르면 메뉴로 돌아가고, 메뉴에서 누르면 끝납니다. 게임패드로는 일시정지(Start)한 뒤 왼쪽 트리거로 돌아갑니다. 끊긴 플레이어는 메뉴의 `GO BACK TO`로 자기 자리에 돌아옵니다. 명령줄의 `--host`와 `--connect`는 메뉴 없이 같은 일을 합니다. 네트워크에서 달라지는 규칙은 없습니다. 연결이 끊긴 플레이어는 회색으로 멈추고, 호스트가 게임을 닫거나 메뉴로 돌아가면 상대 창에 `CONNECTION LOST`가 나옵니다. 누구나 새 판을 시작할 수 있습니다.

```powershell
target\release\orr.exe new C:\Games\our_game --template coop
cd C:\Games\our_game
cargo run --profile iterate -- --host                       # 첫 번째 터미널
cargo run --profile iterate -- --connect 127.0.0.1:7777     # 두 번째 터미널
```

메뉴로 연 게임은 같은 네트워크의 다른 컴퓨터도 7777 포트로 들어올 수 있습니다(호스트의 방화벽이 허용해야 합니다. 접속은 TCP, 게임 찾기는 UDP입니다). 명령줄에서는 `--host 0.0.0.0:7777`로 열고 호스트의 주소로 접속합니다. 창은 바로 열리고, 상대가 들어올 때까지 기다린다는 안내와 상대가 접속할 주소를 보여 줍니다(네트워크가 여러 개인 컴퓨터에서는 다른 주소가 나올 수 있습니다). Escape로 그만두거나 메뉴로 돌아갑니다. 연결은 암호화하지 않으므로 같은 컴퓨터나 믿는 네트워크에서만 씁니다. 이 템플릿에는 저장이 없습니다. 원리는 튜토리얼 [4단계](tutorial/step4-local-server.md)와 [5단계](tutorial/step5-reconnect.md)에 있습니다.

### 연기, 불꽃, 먼지가 따라오게 하기

`Trail`은 물체에서 계속 나와 그 자리에 남았다가 작아지며 사라지는 점들입니다. 로켓의 불꽃, 총알이 지나간 줄, 달릴 때의 먼지에 씁니다. 이벤트는 필요 없고, 뷰의 `trail`이 어느 물체에서 나오는지 정합니다.

```rust
impl View2D for Look {
    // ... camera, backdrop

    fn trail(&self, frame: FrameView<'_>, item: &RenderItem) -> Option<Trail> {
        let ship = frame.get::<Ship>(item.entity)?;
        ship.thrust.then(|| Trail::new([1.0, 0.6, 0.2]).from([-0.5, 0.0, 0.0])) // 엔진을 켠 동안만, 배의 뒤에서
    }
}
```

- 3D의 `View3D::trail`도 같습니다. 받는 것만 `&RenderItem3`입니다.
- 뒤에 `.rate(30.0)`(1초에 나오는 점의 수, 500까지), `.size(0.1)`(반지름), `.seconds(0.6)`(점이 남는 시간, 10초까지), `.speed(0.3)`(흩어지는 빠르기. 0이면 지나간 줄에 그대로 남습니다), `.push([0.0, 1.0, 0.0])`(모든 점에 더하는 속도), `.gravity(9.8)`을 붙입니다.
- `.from([x, y, z])`는 물체의 가운데에서 잰 자리이고 물체와 함께 돕니다. `push`는 돌지 않으므로 연기는 늘 위로 갑니다.
- `None`을 돌려주거나 물체가 사라지면 새로 나오지 않고, 나온 점은 제 시간 동안 남습니다.
- 1초에 나오는 점의 수는 프레임 속도와 상관없습니다. 빠른 물체 뒤에서도 점이 뭉치지 않고 지나간 길에 고르게 놓입니다.
- 1초에 100보다 빠르게 움직인 물체는 순간이동한 것으로 보고 그 길에는 점을 놓지 않습니다. 정말 그렇게 빠른 것에는 `.top_speed(300.0)`처럼 올립니다.
- 2D에서는 물체 뒤에 그립니다. `draw_order`가 같은 물체보다 뒤, 더 낮은 물체와 `backdrop`보다 앞입니다.
- 그림 파일로 확인할 때는 `--screenshot a.png --frames 60`을 씁니다. `--ticks`는 여러 틱을 그림 한 장 사이에 돌리므로 지나간 길이 없어 점이 물체에 모여 나옵니다.
- 화면에만 있어서 게임 상태, 저장, 기록은 달라지지 않습니다. 일시정지하면 멈추고, 다시 시작하거나 저장을 불러오면 지워집니다. 모두 합쳐 한꺼번에 2,048개까지 있고, 넘으면 오래된 것부터 지웁니다. 점은 둥근 모양뿐이고, 3D에서는 투명해지지 않고 작아지기만 합니다. 한 물체에 하나만 됩니다.

### 얻은 점수를 글자로 띄우기

`Popup`은 한곳에서 떠오르며 흐려지는 짧은 글자입니다. 얻은 점수나 피해량을 그 자리에 보여 줄 때 씁니다. `Burst`처럼 이벤트에서 만들고, 둘을 함께 써도 됩니다.

```rust
.on_event_popup(|picked: &Picked| Some(Popup::flat([fp_to_f32(picked.at.x), fp_to_f32(picked.at.y)], [1.0, 0.85, 0.25], format!("+{}", picked.value))))
```

- 2D는 `Popup::flat([x, y], 색, 글)`, 3D는 `Popup::new([x, y, z], 색, 글)`입니다. 뒤에 `.size(20.0)`(대문자 높이, 픽셀. 큰 창에서는 저절로 커집니다), `.rise(1.0)`(떠오르는 거리, 게임 세계의 단위), `.seconds(0.8)`(10초까지)을 붙입니다. `None`을 돌려주면 그 이벤트는 글자가 없습니다.
- 네트워크 예측, 일시정지, 다시 시작에서는 위의 효과와 똑같이 움직입니다. 예측이 틀렸으면 글자도 사라집니다.
- 이벤트가 아닌 때에는 뷰에서 `ctx.popup(..)`을 한 번 부릅니다.
- 그리는 순서와 한계는 아래의 이름표와 같습니다. 한 줄만 되고, 같은 자리에 한꺼번에 띄우면 겹칩니다. 화면에 한꺼번에 128개까지 있습니다.

`orr new --template coop` 게임이 동전에서 `+1`, `+3`을 띄웁니다. 전에 만든 프로젝트에서는 위의 줄을 더합니다.

### 맞거나 터질 때 화면 흔들기

`Shake`는 잠깐 카메라를 흔들고 점점 가라앉힙니다. 2D와 3D에서 모두 됩니다. `Burst`처럼 이벤트에서 만듭니다. 아래의 `Hit`은 게임의 규칙이 내보내는 이벤트입니다.

```rust
.on_event_shake(|_: &Hit| Some(Shake::new(0.3)))
```

- 값은 그림이 가장 멀리 움직이는 거리(게임 세계의 단위)입니다. 뒤에 `.seconds(0.3)`(10초까지)을 붙입니다. `None`을 돌려주면 그 이벤트에는 흔들리지 않습니다. 흔들림을 끄는 설정도 이렇게 만듭니다.
- 3D에서는 눈의 자리는 그대로 두고 방향만 흔들어, 카메라가 벽을 뚫지 않습니다. 값은 카메라가 바라보는 점(`target`)의 거리에서 잰 것이라, 1인칭처럼 `target`이 가까우면 작은 값을 씁니다.
- 한꺼번에 여러 번 흔들어도 가장 센 것보다 멀리 가지 않습니다.
- 화면 글자와 판, 마우스가 가리키는 자리는 흔들리지 않습니다. 그래서 조준이 틀어지지 않습니다.
- 2D의 `camera_bounds` 안에서도 흔들리므로, 레벨 끝에서는 그 순간 밖이 조금 보일 수 있습니다.
- 네트워크 예측, 일시정지, 다시 시작에서는 위의 효과와 똑같이 움직입니다. 예측이 틀렸으면 바로 멈춥니다.
- 이벤트가 아닌 때에는 뷰에서 `ctx.shake(..)`를 한 번 부릅니다. 네트워크 게임에서 맞은 플레이어의 창만 흔들려면 `SceneView::on_event`의 `EventState::Verified`에서 `ctx.is_local(자리)`를 보고 부릅니다.

### 맞거나 레벨이 바뀔 때 화면을 색으로 덮기

`Flash`는 게임 세계를 색으로 덮었다가 서서히 걷습니다. 2D와 3D에서 모두 됩니다. `Burst`처럼 이벤트에서 만듭니다. 아래의 `Hit`은 게임의 규칙이 내보내는 이벤트입니다.

```rust
.on_event_flash(|_: &Hit| Some(Flash::new([0.9, 0.1, 0.1, 0.35])))
```

- 색의 네 번째 값은 처음의 불투명도입니다. 1이면 처음에는 세계가 전혀 보이지 않습니다. 뒤에 `.seconds(0.3)`(걷히는 시간, 10초까지)을 붙입니다.
- **새 레벨을 어둠에서 서서히 보이려면** `level::enter`를 부르는 규칙이 같은 틱에 이벤트를 내보내고, 그 이벤트에서 `Flash::new([0.0, 0.0, 0.0, 1.0]).seconds(0.8)`을 만듭니다. 전 레벨은 어두워지지 않고 바로 가려집니다.
- 이름표와 떠오르는 글자는 덮이고, 화면 글자와 `panel`, `picture`는 그 위에 그대로 보입니다.
- 한꺼번에 여러 번 덮어도 가장 진한 것보다 진해지지 않습니다. 세게 번쩍이는 화면이 힘든 사람도 있으므로 불투명도를 낮게 두고, 끄는 설정을 만들려면 `None`을 돌려줍니다.
- 네트워크 예측, 일시정지, 다시 시작에서는 위의 효과와 똑같이 움직입니다. 예측이 틀렸으면 바로 걷힙니다.
- 이벤트가 아닌 때에는 뷰에서 `ctx.flash(..)`를 한 번 부릅니다.

### 일어난 자리에서 소리 나게 하기

`App::on_event_sound`의 소리는 어디서 일어난 일이든 똑같이 들립니다. `App::on_event_sound_at`을 쓰면 화면 오른쪽의 일은 오른쪽 스피커에서, 먼 곳의 일은 작게 들립니다. 2D와 3D에서 모두 됩니다. `on_event_sound` 줄을 아래처럼 바꿉니다.

```rust
.sound_file("pickup", data_file("assets/pickup.wav"))
.on_event_sound_at(|picked: &Picked| Some(SoundAt::flat([fp_to_f32(picked.at.x), fp_to_f32(picked.at.y)], "pickup")))
```

- 2D는 `SoundAt::flat([x, y], 이름)`, 3D는 `SoundAt::new([x, y, z], 이름)`입니다. `None`을 돌려주면 그 이벤트는 소리가 없습니다.
- 귀는 카메라를 따라갑니다. 카메라가 움직이면 나고 있는 소리의 쪽과 크기도 따라 바뀝니다. 화면 흔들기(`Shake`)에는 흔들리지 않습니다.
- 정하지 않으면 2D에서는 화면 안의 소리가 거의 제 크기로 들리고, 화면 세 개쯤 떨어지면 들리지 않습니다. 3D에서는 눈에서 카메라가 바라보는 점까지의 거리(적어도 5)의 2배까지 제 크기이고 6배부터 들리지 않습니다.
- 직접 정하려면 `.reach(8.0, 30.0)`을 붙입니다. 귀에서 8까지는 제 크기이고 30부터 들리지 않습니다. 1인칭 게임은 카메라가 바라보는 점이 눈 바로 앞일 때가 많으므로 직접 정하는 편이 좋습니다.
- 소리가 나는 자리는 이벤트가 일어난 자리로 고정됩니다. 움직이는 물체를 따라가지 않고, 벽에 막히지도 않습니다.
- 이벤트가 아닌 때에는 뷰에서 `ctx.audio().play_placed(&SoundAt::new(..))`를 한 번 부릅니다. 귀를 직접 두려면 뷰에서 `ctx.audio().set_listener(..)`를 부릅니다. 그 뒤로는 카메라를 따라가지 않습니다.
- 네트워크 예측, 음량 설정, `.sound_volume(..)`은 다른 이벤트 소리와 같습니다.

### 캐릭터 위에 이름과 체력 쓰기

`ctx.draw().label([x, y], 크기, 색, "글")`은 게임 세계의 한 점 위에 글자를 가운데로 맞춰 씁니다. 카메라가 움직이면 같이 움직입니다. 3D는 `label3([x, y, z], ..)`입니다. 뷰에서 매 프레임 부릅니다.

```rust
#[derive(Default)]
struct NameTag;

impl EntityView<Together> for NameTag {
    fn on_update(&mut self, ctx: &mut ViewContext<'_, Together>, entity: Entity, pose: Option<Transform2>) {
        let (Some(pose), Some(player)) = (pose, ctx.predicted().get::<Player>(entity).copied()) else { return };
        let size = 14.0 * ctx.ui_scale();
        ctx.draw().label([pose.pos.x, pose.pos.y + 0.5], size, [1.0; 4], &format!("P{}", player.slot + 1));
    }
}

// main에서: .entity_view::<Player>(NameTag::default)
```

- 자리는 `pose`에서 얻습니다. 프레임의 위치를 쓰면 틱 사이에서 그림과 글자가 어긋납니다. 3D 게임은 `on_update3`을 씁니다.
- 크기는 대문자 높이(픽셀)입니다. 멀리 있어도 작아지지 않습니다.
- 물체보다 위에, `panel`과 화면 글자보다 아래에 그립니다. 배경을 어둡게 덮는 설정 화면은 글자를 가리지만, 배경이 없는 일시정지 화면에서는 물체처럼 비쳐 보입니다. 3D에서는 벽 뒤에 있는 점의 글자도 보이고, 카메라 뒤에 있는 점의 글자는 나오지 않습니다.
- 한 줄만 되고, 글자끼리 겹쳐도 비켜 주지 않습니다.

`orr new --template coop` 게임이 이것으로 플레이어 위에 `P1`, `P2`를 쓰고, 네트워크에서는 자기 캐릭터에 `YOU`를 씁니다.

### 규칙 시험하기

```powershell
cargo test --profile iterate
```

세 템플릿의 `src/tests.rs`는 창 없이 레벨을 플레이해 규칙을 확인합니다. 규칙을 더하면 시험도 하나 더합니다. 시험은 `orr_app::RulesTest`를 씁니다.

```rust
let mut game = RulesTest::<Collect>::new(include_str!("../scenes/level.scene.yaml"), scene_types, 1); // 플레이어 1명
let player = game.entity("player");               // 씬 파일의 이름
game.hold(PlayerSlot(0), Move { dx: 1, dy: 0 });  // 다음 hold까지 누르고 있기
let events = game.run(10);                        // 10틱을 돌리고 이벤트를 받는다
assert_eq!(game.frame().get::<Pos>(player).unwrap().x, STEP.mul_int(10));
game.check_replay();                              // 같은 입력으로 다시 돌려 같은지 본다
```

- `edit`는 시험할 상황을 만들고(개체를 옮기거나 값을 바꿈), `send`는 명령을, `signal`은 연결 끊김과 재접속을 보냅니다.
- `check_replay`는 규칙이 게임 상태 밖의 것(`static`, 시계, `HashMap`의 순서 등)을 쓰면 처음 달라진 틱과 달라진 컴포넌트의 이름을 알려 줍니다. 그 컴포넌트를 바꾸는 규칙부터 봅니다. 난수를 다른 횟수로 뽑은 것과 개체를 다르게 만든 것도 따로 알려 줍니다. 그런 규칙은 저장과 네트워크 게임을 망가뜨립니다. 시험이 실제로 지나간 틱만 확인하므로, 새 규칙이 일어나는 입력을 넣어야 합니다.
- 씬 파일 없이 `Game::setup`으로 시작하는 게임(`App::scene`을 부르지 않는 게임)은 `RulesTest::<내 게임>::from_setup(설정, 플레이어 수)`로 시작합니다. 설정은 `Game::Config` 값이고, 없으면 `()`입니다. 이름이 없으므로 개체는 `game.frame().iter::<Score>()`처럼 컴포넌트로 찾습니다. 예는 [튜토리얼 3단계](tutorial/step3-two-players.md#창-없이-확인하기)에 있습니다.
- 난수 시드는 `App`의 기본값(42)입니다. `App::seed`를 부르는 게임은 시작할 때 같은 값을 넣습니다: `RulesTest::<Collect>::new(..).seed(7)`. 첫 `run`이나 `edit`보다 먼저 부릅니다. `for seed in 0..20`처럼 여러 시드로 돌리면 난수를 쓰는 규칙이 한 번의 운으로 통과하는지 볼 수 있습니다.
- 규칙은 틱만 세고 1초가 몇 틱인지는 읽지 못하므로, `App::tick_rate`는 시험 결과를 바꾸지 않습니다. 기본값에서는 60틱이 1초입니다.
- 전에 만든 프로젝트는 `src/tests.rs`를 만들고 `src/main.rs` 끝에 `#[cfg(test)] mod tests;`를 더하면 됩니다.

### 플레이 기록하고 다시 보기

버그가 나온 플레이를 파일로 남기고 똑같이 다시 봅니다. `App`을 쓰는 게임이면 코드를 고칠 것 없이 됩니다.

```powershell
cargo run --profile iterate -- --record bug.orrp      # 플레이하고 창을 닫으면 파일이 생깁니다
cargo run --profile iterate -- --replay bug.orrp      # 같은 플레이를 창에서 봅니다
cargo run --profile iterate -- --replay bug.orrp --ticks 600   # 600틱까지 바로 가서 멈춥니다
```

재생하는 창에서 쓰는 키입니다. 멈춘 동안 창 제목이 지금 틱을 보여 주므로, 그 번호를 `--ticks`나 규칙 시험의 `game.run(..)`에 넣을 수 있습니다(저장을 불러와 시작한 기록이면 `run`에는 시작 틱을 뺀 수를 넣습니다).

| 키 | 하는 일 |
|---|---|
| K | 멈춤, 다시 재생. 끝에서 누르면 처음부터 |
| J, L | 1초 뒤로, 1초 앞으로. 누르고 있으면 계속 갑니다 |
| 쉼표, 마침표 | 한 틱 뒤로, 한 틱 앞으로 가서 멈춤 |

기록한 플레이는 그대로 규칙 시험이 됩니다. 파일을 `src/`에 두고 `src/tests.rs`에서 돌리면, 규칙을 고칠 때까지 실패하고 고친 뒤에는 같은 버그가 돌아오는지 지킵니다.

```rust
#[test]
fn the_coin_at_the_edge_can_be_taken() {
    let mut game = RulesTest::<Collect>::from_recording(include_bytes!("bug.orrp"));
    game.run(game.recorded_ticks());                 // 기록 끝까지. 숫자를 넣으면 그만큼만
    let (_, score) = game.frame().iter::<Score>().next().unwrap(); // 기록에는 이름이 없어 컴포넌트로 찾는다
    assert_eq!(score.points, 3);
}
```

- 기록이 남은 동안 `hold`, `send`, `signal`은 거절합니다. 끝난 뒤에는 플레이어가 마지막에 누르던 것을 계속 누르고 있고, 다른 시험처럼 이어 갑니다. 규칙이 패닉으로 죽은 기록이면 시험도 그 틱에서 같은 패닉으로 실패합니다.
- 컴포넌트, 입력, 명령의 모양을 바꾸면 시험이 이유를 말하며 멈춥니다. 다시 플레이해 기록하거나, 같은 상황을 `edit`로 만드는 시험으로 바꿉니다. 오래 둘 시험은 `edit`로 쓰는 편이 낫습니다.

- 파일에는 첫 상태와 틱마다의 입력이 들어갑니다. 재생은 지금 코드의 규칙을 그 입력으로 다시 돌리는 것이라, 디버거를 붙이거나 출력을 넣고 같은 순간을 몇 번이든 볼 수 있습니다.
- 규칙이 패닉으로 죽어도 그 틱까지 기록되고, 재생하면 같은 틱에서 죽습니다. 강제 종료나 스택 넘침으로 죽은 플레이는 남지 않습니다.
- `App::crash_report`를 쓰는 게임(`orr new`의 모든 템플릿)은 `--record` 없이도 죽은 판을 `crash.txt` 옆 `crash.orrp`에 남깁니다([죽은 이유 남기기](app-saves-audio.md#죽은-이유-남기기)). 플레이어에게 이 파일을 받아 `--replay`로 봅니다.
- 규칙을 고친 뒤 재생하면 창 제목과 터미널이 처음 달라진 틱을 알려 줍니다. 고친 적이 없는데 달라지면 규칙이 게임 상태 밖의 것을 쓰는 것입니다([규칙 시험하기](#규칙-시험하기)의 `check_replay`).
- 묶은 게임(`orr pack`)도 같은 옵션을 받으므로, 버그를 만난 사람에게 파일을 받아 볼 수 있습니다. 재생은 같은 게임에서만 됩니다. 컴포넌트, 입력, 명령의 모양을 바꾸면 옛 기록은 열리지 않습니다. 레벨 파일을 고친 것은 재생에 나타나지 않습니다(첫 상태가 기록에 있습니다).
- 있는 파일은 덮어쓰지 않고 `bug-2.orrp`처럼 번호를 붙입니다. 다시 시작하거나 저장을 불러오면 그때까지가 한 파일이고, 그 뒤는 다음 번호입니다.
- 재생하는 동안 입력은 게임에 들어가지 않고, 저장과 자동 저장, 다시 시작도 없습니다. 제목 화면이 있는 게임은 시작을 눌러야 재생이 흐릅니다.
- 되감아도 지금 코드의 규칙으로 다시 계산한 상태를 보여 줍니다. 규칙을 고쳐 기록과 달라진 뒤로는 기록해 둔 중간 상태를 쓰지 않으므로, 긴 기록에서는 되감기가 느릴 수 있습니다. 건너뛴 구간의 이벤트(소리, 효과)는 나오지 않고, 뷰는 저장을 불러왔을 때처럼 `on_resync`와 `on_load`를 받습니다.
- 네트워크 게임도 됩니다. `--record`를 `--host`나 `--connect`와 함께 쓰거나, `--record`만 주고 메뉴에서 호스트·접속을 고릅니다. 창마다 자기 파일을 남기므로 버그를 본 사람의 창에서 기록합니다. 재생은 네트워크 없이 `--replay`만으로 하고, 기록한 사람의 자리에서 봅니다.
  - 모든 플레이어의 입력이 확정된 틱만 들어갑니다. 예측했다가 되돌린 순간은 재생에 나오지 않습니다. 게임 중에 들어왔거나 다시 접속한 창은 들어온 때부터 기록합니다.
  - 규칙이 패닉으로 죽으면, 아직 확정되지 않은 틱도 그 창이 예상한 입력으로 죽은 틱까지 남깁니다.
  - `--record`와 `--replay`는 `--erp`와 함께 쓸 수 없습니다. `--erp` 게임의 기록은 `orr sim stop --replay-out <파일>`이 씁니다.

### 느린 곳 찾기

```powershell
cargo run --profile iterate -- --times                      # 창 오른쪽 위에 지난 1초의 시간이 나옵니다
cargo run --profile iterate -- --replay bug.orrp --times    # 같은 플레이를 고치기 전과 후에 재어 비교합니다
```

`App`을 쓰는 게임이면 코드를 고칠 것 없이 됩니다. 창을 닫으면 실행 전체의 평균과 가장 느린 값을 터미널에 적습니다.

| 줄 | 재는 것 |
|---|---|
| `picture` | 그림 한 장의 전체 시간. 60 Hz 화면이면 16.7 ms입니다 |
| `game` | 창이 틱을 돌리고 상태를 뷰에 넘기는 시간. 네트워크 게임은 규칙이 다른 스레드에서 돌아 넘기는 시간만 듭니다 |
| `views` | 입력 함수, 뷰, 틱 사이의 움직임 계산. 창의 크기나 상태를 묻는 시간도 들어갑니다 |
| `drawing + display` | 그리기와 화면을 기다린 시간. `--no-vsync --fps-limit 0`을 더하면 기다림이 줄어 그리기에 가까워집니다 |
| `tick`과 그 아래 | 틱 하나와 규칙마다의 시간. 느린 규칙이 위에 옵니다 |

- 규칙의 이름은 `fn_systems![move_player, collect_coins]`처럼 대괄호와 느낌표로 쓴 목록에서 나옵니다. 전에 만든 프로젝트의 `fn_systems([..])`는 모두 같은 이름으로 나오므로 이 모양으로 바꿉니다. 게임의 결과는 같습니다.
- 처음 그림 10장은 세지 않습니다(창과 셰이더를 기다립니다). 네트워크 게임의 틱에는 롤백으로 다시 돌린 틱도 들어갑니다.
- GPU가 일한 시간은 따로 재지 않습니다. `--erp` 실행에서는 틱과 규칙이 나오지 않으니 `orr profile`을 씁니다([profiler.md](profiler.md)).
- 최종 속도는 `cargo run --release`로 잽니다. `iterate`는 규칙이 조금 느립니다.

### 실행 중인 내 게임 보고 고치기

프로젝트 폴더에서 `erp` 기능을 켜고 `--erp`로 실행하면 게임이 평소처럼 돌면서 `orr`에 응답합니다.

```powershell
cargo run --profile iterate --features orr_app/erp -- --erp --erp-dev
```

다른 터미널에서 씁니다(`set`의 이름과 필드는 2D 템플릿 기준입니다. 3D는 `Body.pos=[3,3,1]`처럼 씁니다).

```powershell
target\release\orr.exe scene --components      # 개체와 내 컴포넌트
target\release\orr.exe sim stop                # 레벨을 고치려면 먼저 멈춥니다. 창은 레벨을 그립니다
target\release\orr.exe set player Pos.x=3
target\release\orr.exe save --write            # scenes/level.scene.yaml에 저장
target\release\orr.exe save --write --as level2  # 옆에 새 레벨로 저장. 여는 것은 load <파일>
target\release\orr.exe sim start
target\release\orr.exe sim play
```

`sim pause`, `sim step 10`, `undo`, `redo`, `apply`도 됩니다. `--erp-dev`는 이 컴퓨터의 모든 프로그램에 모든 권한을 줍니다. 토큰을 쓰려면 대신 `--erp-token 이름:토큰:권한`을 씁니다. `--erp-dev`는 루프백 주소에서만 됩니다. 네트워크 게임(`--host`, `--connect`)에서는 거절합니다. `orr pack`은 이 기능 없이 빌드합니다. `--erp` 실행에서는 게임 저장 칸, 자동 저장, `App::bot`이 동작하지 않고, 뷰는 플레이어 신호를 받지 않습니다.

에디터도 같은 게임에 붙습니다. 게임을 `--erp --erp-dev`로 먼저 실행한 뒤 엔진 폴더에서 실행합니다.

```powershell
cargo run --release -p orr_editor -- --connect ws://127.0.0.1:7777
```

에디터는 게임이 알려 준 자기 컴포넌트를 Hierarchy와 Inspector에 보여 줍니다. 게임이 실행 중이면 고친 값은 임시이므로, `Stop`을 누르고 고친 뒤 `File > Save`를 누릅니다. 저장되는 파일은 그 게임의 레벨 파일입니다. `orr_physics3d` 물체가 있는 게임은 3D 화면에서 고르고 옮길 수 있습니다. 2D 게임은 개체의 위치에 이름이 붙은 동그란 표시를 그리며, 표시를 눌러 고르고 끌어 옮깁니다. 표시는 `pos`나 `position`이라는 `FPVec2` 필드, 또는 숫자 필드 `x`와 `y`(`z` 없음)가 있는 컴포넌트를 찾아 그립니다. 한 개체에 여럿이면 이름에 `Pos`가 든 것을 먼저 씁니다. `orr_physics`의 `Body`와 `Collider`가 있는 개체는 표시 대신 충돌체의 실제 크기와 회전으로 그리고, 그 안을 눌러 고르고 끕니다(위치는 `Body.pos`가 정합니다). `Joint`는 선으로 보이며, 고르면 양 끝을 끌어 옮길 수 있습니다. 화면에서 표시보다 작은 충돌체는 확대할 때까지 표시로 보입니다. 게임이 직접 그리는 모양과 색은 옆의 게임 창에서 봅니다. 위치를 찾지 못한 게임은 그리지 않습니다. `File > Save As…`에 `level2.scene.yaml`처럼 이름만 적으면 레벨 파일 옆에 새 레벨을 저장하고, `File > Open scene…`은 그 폴더의 다른 레벨을 엽니다. 연 뒤 `Play`를 누르면 게임이 그 레벨로 돕니다. 이미 있는 다른 레벨은 덮어쓰지 않습니다. 게임이 이 컴퓨터에서만 접속을 받을 때(루프백 주소) 됩니다. 게임을 다시 실행하면 코드에 적힌 원래 레벨에서 시작합니다. 에이전트가 만든 제안은 `Stop` 상태에서 `Agent` 탭의 `Preview`를 누르면 받아들인 뒤의 장면을 보여 줍니다. 2D 게임은 위치 표시, 충돌체, 조인트로, `orr_physics3d` 물체가 있는 게임은 물체와 조인트를 3D 화면에 그립니다. 하늘색은 바뀐 것, 초록색은 더해진 것, 흐린 선은 지워진 것이나 옛 자리입니다. 보는 동안에는 고칠 수 없습니다. 게임을 닫으면 에디터가 알려 주고, 다시 실행한 뒤 `Reconnect`를 누릅니다.

3D 템플릿의 레벨(바닥, 벽, 상자, 보석, 공, 해)은 물리와 조명 컴포넌트만 써서 에디터에서 그대로 열립니다. 엔진 폴더에서 실행하고, 고친 뒤 `File > Save`를 누르고 게임을 다시 실행합니다.

```powershell
target\release\orr_editor.exe --game yard3d --scene C:\Games\my_3d_game\scenes\level.scene.yaml
```

에디터는 자체 색과 카메라로 그립니다. `Play`는 물리만 돌리며 게임 규칙(키, 보석, 점수)은 들어 있지 않고, 2D 템플릿의 레벨은 게임 전용 컴포넌트를 써서 에디터에서 파일로 열리지 않습니다. 실행 중인 게임에 붙으면 2D와 3D 모두 고칠 수 있습니다(위의 `--connect`).

폴더는 없거나 비어 있어야 합니다. 이름을 크레이트 이름으로 쓸 수 없으면(한글, 공백, 숫자로 시작) `--name`을 주고, `orr.exe`를 다른 곳에 두었으면 `--engine <저장소 경로>`를 줍니다. 아래는 에디터에서 여는 프로젝트입니다.

윈도우에서 새로 만들 수 있는 프로젝트 종류는 Room(3D 방 탈출), Arena(2D 두 명 경기장), Collect(2D 모으기·피하기)입니다. Room은 아래 `orr_new_room`과 에디터 메뉴로 만들고, Arena와 Collect는 이 절 끝의 `orr_new_arena`로 만듭니다.

```powershell
target\release\orr_new_room.exe --output C:\Games\MyRoom --seed room-01
target\release\orr_editor.exe --room-project C:\Games\MyRoom
```

`--output`은 아직 없는 폴더의 절대 경로여야 하고, 상위 폴더는 있어야 합니다. 같은 시드는 같은 프로젝트를 만듭니다. 에디터 메뉴의 `File > New Room project…`와 `File > Open Room project…`로도 같은 일을 합니다.

![Room 프로젝트를 연 에디터](images/getting-started-room.png)

3D 뷰포트는 오른쪽 드래그로 돌리고 가운데 드래그로 옮깁니다. 벽이나 열쇠를 골라 Inspector에서 위치를 고치고 `File > Save`로 저장합니다. `Play`를 누른 뒤 위쪽의 `Take control`을 누르면 키보드로 직접 플레이합니다. W A S D 또는 방향키로 움직이고 E로 열쇠를 줍거나 문을 엽니다. 열쇠를 들고 출구에서 E를 누르면 이깁니다.

게임 실행 파일로 직접 실행할 수도 있습니다.

```powershell
target\release\room_escape.exe --project C:\Games\MyRoom
target\release\room_escape.exe --project C:\Games\MyRoom --headless --ticks 120 --capture out.png
```

두 번째 줄은 창 없이 120틱을 돌리고 마지막 화면을 PNG로 저장합니다.

Arena와 Collect는 `orr_new_arena`로 만듭니다. `--output`은 Room과 같은 규칙이고, `--seed`는 영문자·숫자·`.`·`_`·`-` 128자까지입니다. Collect는 새 게임마다 소문자 UUIDv4 `--game-id`가 있어야 합니다. 이 값이 최고 기록의 저장 위치를 정합니다.

```powershell
target\release\orr_new_arena.exe --output C:\Games\MyArena --template arena-2d-v1 --seed arena-01
target\release\arena.exe --project C:\Games\MyArena --headless --ticks 120 --capture out.png

target\release\orr_new_arena.exe --output C:\Games\MyCollect --template collect-dodge-2d-v1 --seed collect-01 --game-id 7b0d0f4e-3c1a-4a52-9d51-0c1f2e3a4b5c
target\release\collect_dodge.exe --project C:\Games\MyCollect --headless --ticks 120 --capture out.png
```

`collect-dodge-ui-2d-v1` 템플릿은 화면 UI와 한글 글꼴까지 넣습니다. 에디터의 `File > New Collect project…` 메뉴는 아직 리눅스에서만 나옵니다. 윈도우에서는 위 명령을 씁니다.

## 6. 내보내기

에디터에서 `File > Export Windows game…`을 쓰거나 명령으로 내보냅니다.

```powershell
$rt = "target\release\room_escape.exe"
$hash = (Get-FileHash $rt -Algorithm SHA256).Hash.ToLower()
target\release\orr_export_windows.exe --project C:\Games\MyRoom --runtime (Resolve-Path $rt) --runtime-sha256 $hash --output C:\Games\MyRoomExport --trusted-runtime
C:\Games\MyRoomExport\run-room-escape.cmd
```

Arena와 Collect도 같은 방식으로 내보냅니다. `orr_export_arena.exe`와 `orr_export_collect.exe`는 같은 인자를 받습니다. 프로젝트의 게임 종류와 실행 파일이 맞아야 하고, 타일맵 프로젝트는 내보낼 수 없습니다.

```powershell
$rt = "target\release\arena.exe"
$hash = (Get-FileHash $rt -Algorithm SHA256).Hash.ToLower()
target\release\orr_export_arena.exe --project C:\Games\MyArena --runtime (Resolve-Path $rt) --runtime-sha256 $hash --output C:\Games\MyArenaExport --trusted-runtime
C:\Games\MyArenaExport\bin\arena.exe --project C:\Games\MyArenaExport\project --headless --ticks 120 --capture out2.png
```

`run-arena.cmd`는 창을 띄우는 시작 파일이라 `--headless` 같은 인자를 넘기지 않습니다. 창 없이 확인할 때는 위처럼 `bin\arena.exe`를 직접 부릅니다.

`--runtime-sha256`은 내보낼 실행 파일이 의도한 빌드인지 확인하는 값입니다. 내보낸 폴더는 엔진 소스 없이 단독으로 실행됩니다. 그 안의 `licenses` 폴더는 엔진과 크레이트의 라이선스 글이니 지우지 말고 함께 나눠 줍니다. 자세한 내용은 [windows-game-export.md](windows-game-export.md)에 있습니다.

## 7. AI 에이전트 연결

```powershell
target\release\orr_editor.exe --erp 127.0.0.1:7777 --erp-dev
target\release\orr.exe status
```

`orr`는 실행 중인 에디터(또는 [`--erp`로 실행한 내 게임](#실행-중인-내-게임-보고-고치기))에 붙어 씬을 읽고, 개체를 고치고, Play를 제어하는 명령 도구입니다. 명령 목록은 `orr help`로 봅니다. MCP를 쓰는 에이전트는 `orr_mcp`를 씁니다. 사용법은 [AGENTS.md](AGENTS.md)에 있습니다.

## 8. 문제 해결

| 증상 | 원인과 해결 |
|---|---|
| `link.exe not found` | Visual Studio Build Tools의 C++ 구성이 없습니다. 1절을 보세요. |
| `orr_new_room requires Windows and --features ...` | `cargo build` 같은 최소 기능 빌드의 실행 파일입니다. `cargo build-all`을 다시 실행합니다. 바뀐 부분만 빌드합니다. |
| 테스트를 돌린 뒤 에디터 메뉴가 줄었다 | `cargo test --release`가 `target\release\`의 실행 파일을 최소 기능 빌드로 바꿉니다. 위와 같이 `cargo build-all`을 다시 실행합니다. |
| `orr_new_arena.exe`, `orr_export_arena.exe`, `orr_export_collect.exe`, `collect_dodge.exe`가 `target\release\`에 없다 | `cargo build` 같은 최소 기능 빌드는 이 파일들을 만들지 않습니다. `cargo build-all`을 실행합니다. |
| `File > New Collect project…`가 메뉴에 없다 | 이 메뉴와 Arena·Collect 내보내기 창은 아직 리눅스에서만 나옵니다. 윈도우에서는 `orr_new_arena`와 `orr_export_arena`·`orr_export_collect`를 씁니다. [progress.md](progress.md)의 알려진 문제를 보세요. |
| 첫 빌드가 오래 걸린다 | 의존성이 600개 넘게 있어서 처음에는 10분쯤 걸립니다. 그 뒤로는 바뀐 크레이트만 빌드합니다. 한 부분만 고쳤을 때는 `cargo test --release -p <크레이트>`로 좁혀서 확인합니다. |
| 에디터 창이 뜨지 않거나 그래픽 오류 | `$env:WGPU_BACKEND = "vulkan"` 또는 `"dx12"`로 백엔드를 정해 다시 실행합니다. 에디터의 그래픽 초기화가 이 변수를 읽습니다. |

## 9. 다음에 읽을 문서

- [tutorial/README.md](tutorial/README.md): 빈 프로젝트에서 작은 게임을 만드는 5단계 튜토리얼 (창, 입력, 한 화면 2인, 서버 2창, 재접속)
- [design-v1.md](design-v1.md): 결정론, 롤백, ECS의 설계와 확정 결정
- [rendering-architecture.md](rendering-architecture.md): 조명, 재질, 표면 셰이더, 후처리 효과(SSAO, SSR, 볼류메트릭 안개, 피사계 심도, 모션 블러, 툰, 외곽선, FXAA, TAA, 업스케일 포함), 노멀 맵
- [animation.md](animation.md): 스켈레탈 애니메이션, 상태 머신, 블렌드 스페이스, 레이어, IK
- [examples/static-game-starter](../examples/static-game-starter/README.md): 내 Rust 게임을 에디터와 런타임에 등록하는 예제
- [progress.md](progress.md): 지금 되는 것과 알려진 문제
