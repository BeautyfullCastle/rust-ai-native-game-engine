# 게임 로직 반복 속도: 정적 Rust 수정→재빌드→실행 (첫 측정)

2026-12-21 · [설계 v2](design-v2.md) §4의 WASM 스크립팅 판단 자료. 무개입 성공률 측정이 아니다(그건 모델 호출이 필요해 아직 미측정).

## 무엇을 쟀나

`tools/logic_iteration_bench.py`가 `examples/static-game-starter/src/delivery.rs`의 게임 로직 한 줄(`setup()`의 배달 목표 x값)을 실제로 바꾸고, `cargo build -p orr_static_starter --bin <bin>`을 돌리고, headless `player`로 배달 승리 trace(5틱)를 실행해 각 단계의 벽시계 시간을 잰다. 반복마다 값이 5↔6으로 바뀌어 매번 진짜 소스 변경이다. 끝나면 파일을 원래대로 되돌린다.

```sh
python3 tools/logic_iteration_bench.py --profile dev --bin player --no-default-features --reps 3 --target-dir <빈 폴더>
python3 tools/logic_iteration_bench.py --profile release --bin editor --reps 3 --no-run   # 또는 --profile iterate
```

환경: 리눅스 x86_64 4코어, 메모리 15GB, rustc 1.97.0, 기본 링커. 프로필은 저장소 그대로(release = thin LTO, `codegen-units = 1`, `debug = 0`). 각 경우 3회, 값은 중앙값.

## 결과

| 경우 | 처음 빌드(크레이트 수) | 수정 후 재빌드 | 실행 | 재빌드 비중 |
|---|---|---|---|---|
| dev `player`, 에디터 기능 없음 | 22.1초(70) | **0.81초** | 0.003초 | 99.6% |
| dev `player`, 기본 기능(에디터 포함) | 92.1초(322) | **2.10초** | 0.003초 | 99.9% |
| dev `editor` | (위에 이어서) 2.75초 | **2.69초** | 창 없음, 안 잼 | — |
| dev `cargo test --test acceptance` | — | **3.85초** | 0.58초(9개 통과) | 87% |
| release `player`, 에디터 기능 없음 | 31.9초(70) | **6.86초** | 0.002초 | 99.97% |
| release `editor` | 192.8초(322) | **63.8초** | 창 없음, 안 잼 | — |

모든 재빌드에서 다시 컴파일된 크레이트는 `orr_static_starter` 하나였다. 로직이 말단 크레이트에 있기 때문이다. `orr_games`처럼 여러 크레이트가 기대는 곳의 로직을 고치면 그 위 크레이트도 다시 빌드돼 더 오래 걸린다(이번엔 안 잼).

## `iterate` 프로필 (2026-12-22)

위 표의 가장 느린 칸(release 에디터)을 줄이려고 `Cargo.toml`에 `iterate` 프로필을 넣었다. release와 같은 최적화 수준에서 LTO를 끄고, `codegen-units = 16`, 증분 컴파일을 켠 것이다.

```sh
cargo run --profile iterate -p orr_static_starter --bin editor -- delivery examples/static-game-starter/scenes/delivery.scene.yaml
```

같은 날 같은 컨테이너에서 이어서 쟀다(기본 기능, 3회 중앙값). 이날은 컨테이너가 전날보다 느려 release 에디터가 64초가 아니라 86초였으므로, 아래 두 열끼리만 비교한다.

| 경우 | release | `iterate` |
|---|---|---|
| 에디터 처음 빌드(322 크레이트) | 276초 | 248초 |
| 에디터 수정 후 재빌드 | **86.1초** | **2.45초** |
| `player` 수정 후 재빌드 | 33.3초 | 2.21초 |
| `orr_session` 1천 개체 틱 | 14.8 / 8.9µs | 17.8 / 13.3µs |
| `orr_session` 1만 개체 틱 | 239 / 191µs | 217 / 245µs |
| `orr_session` 8틱 재시뮬(1만 개체) | 777 / 718µs | 1075 / 943µs |

- 시뮬 속도는 두 번씩 번갈아 짧게(3초) 잰 값이고 흔들림이 크다. 8틱 재시뮬은 `iterate`가 약 1.3–1.4배 느렸다. 성능 측정과 배포에는 계속 release를 쓴다.
- 결과는 같다. 골든 체크섬 시험이 `iterate`로도 모두 통과하고, `player` 체크섬도 release와 같다.
- 언제 쓰나: 먼저 dev(재빌드 약 2.7초)를 쓰고, 최적화하지 않은 실행이 너무 느린 게임이면 `iterate`를 쓴다. 빌드 폴더(`target/iterate`)가 따로 생겨 처음 한 번은 전체 빌드를 한다.
- `orr_pkg bootstrap-user-game`과 `tools/bootstrap_user_game.py`가 만드는 새 프로젝트에도 같은 프로필이 들어간다. 이미 만든 프로젝트는 엔진 `Cargo.toml`의 `[profile.iterate]` 절을 복사한다.

## 해석

- 짧은 headless 실행 기준으로는 재빌드가 반복 시간의 거의 전부다. 하지만 설계 v2의 WASM 진입 기준(build/link 비중 30%)은 **과제 전체 시간**(모델이 생각하는 시간, 시험, 실행 포함)에 대한 비중이다. 이 표의 비중을 그 기준에 그대로 대면 안 된다.
- 절대값으로 보면 dev 프로필 반복은 1–4초다. WASM 스크립팅이 줄일 수 있는 건 반복당 몇 초다. 에이전트 한 번의 응답 시간(보통 수십 초)보다 작다.
- 비용이 큰 곳은 release 에디터 재빌드(약 64초)다. thin LTO와 `codegen-units = 1` 때문이다. 이건 WASM보다 **반복용 빠른 프로필**(dev나 LTO를 끈 release 계열)로 먼저 줄일 수 있다(2026-12-22에 넣었다, 위 절).
- 판단: 지금 수치로는 WASM 스크립팅 프로토타입을 시작할 근거가 약하다. 실제 과제 suite(무개입 성공률 측정)에서 build/link 비중을 잰 뒤 다시 본다. 그때 이 도구를 같이 돌려 빌드 시간을 따로 기록한다.

## 빠진 것

- 창 있는 실행(에디터 Play, 네이티브 player)의 시작 시간은 재지 않았다. GPU·디스플레이가 없다.
- 윈도우(MSVC 링커)·macOS 수치는 없다. 윈도우 링크는 보통 더 느리다.
- `mold`·`lld` 같은 다른 링커, `sccache`, Cranelift 백엔드와 비교하지 않았다.
- 모델의 생각 시간을 포함한 과제 전체 시간은 없다.
