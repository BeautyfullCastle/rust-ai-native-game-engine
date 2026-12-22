# 설계 v2 고정 과제군 v1 (동결, 미측정)

2026-12-21 · [설계 v2](design-v2.md) §2·§3의 무개입 성공률을 잴 **과제 3개 × 시드 3개 = 9회**를 실행 전에 고정한 것이다. 측정 결과가 아니다. 아직 한 번도 돌리지 않았다(#620).

- 원본: `tools/game_suite/suite-v1.json` (`orr.game-suite-manifest/1`)
- 검사: `python3 tools/game_suite_manifest.py --check` (exit 0 통과, 1 실패), 9회 실행 목록은 `--plan`
- 시험: `python3 -B -m unittest tools.test_game_suite_manifest` (CI `golden` 작업에서도 돈다)

## 무엇이 고정됐나

| 항목 | 값 |
|---|---|
| 과제 | `delivery`(배달), `switch_puzzle`(스위치 퍼즐), `action`(액션) — 프롬프트 원문은 JSON의 `tasks[].prompt` |
| 시드 | 1101, 2202, 3303 (player `--seed`와 oracle 입력 생성기에 넘김, provider가 지원하면 모델 샘플링 시드로도 씀) |
| 시작점 | 빈 폴더에 `tools/bootstrap_user_game.py`(`legacy`)로 새 사용자 프로젝트 |
| 예산 | 실행당 wall 3600초·요청 300회·개입 0, 빌드·다운타임·재개 포함, 실패 후 늘리지 않음 |
| 공통 수용 | `builds`, `player_runs`, `input_release`, `restart`, `save_reload`, `replay_recheck` |
| 과제별 수용 | 과제마다 5개(이동/집기/배달/승리/시드 배치, 토글/문 규칙/조합/클리어/함정, 두 행동 독립/쿨다운/적 체력/피해·패배/승리) |
| 실패 분류 | 설계 §3의 8가지(`requirement_or_game_logic` … `not_started_or_unresolved`) |
| 복사 금지 | `static-game-starter`의 `delivery.rs`·`switchboard.rs`, `collect-delivery-game/src`, `room-grid-puzzles` |
| 모델 | 비어 있음(`provider: null`). 소유자 승인 전에는 provider를 적을 수 없다 |

분모는 9회 전부다. 실패·중단·미시작도 센다.

## 동결 방식

`game_suite_manifest.py`의 `FROZEN`에 suite id별 정규 JSON(키 정렬, UTF-8)의 SHA-256을 박았다. JSON을 한 글자라도 고치면 `--check`와 시험이 실패한다. 프롬프트·시드·예산을 바꾸거나 승인된 모델을 적으려면 `suite-v2.json`을 새로 만들고 `FROZEN`에 항목을 **추가**한다(기존 항목은 고치지 않는다). `status: approved`는 provider·버전·token·비용 상한이 모두 있어야 하고 `mock`은 받지 않는다(mock 성공률은 북극성이 아님).

## 복사 금지 판정 (oracle 첫 조각)

`python3 tools/game_suite_copy_check.py --project DIR --provenance RUNNER_COPY.json` (exit 0 통과, 1 실패, 2 입력 오류, JSON 보고서 `orr.game-suite-copy-check/1`). 시험: `python3 -B -m unittest tools.test_game_suite_copy_check`(12개, CI `golden`).

- **판정 대상**: bootstrap `provenance.json`의 `files_sha256`와 다르거나 새로 생긴 파일만(`target/`·`.git/` 제외). bootstrap이 그대로 넣어 준 `delivery.rs`·`switchboard.rs`는 실행이 만든 것이 아니라 판정하지 않는다. 에이전트가 프로젝트 안의 `provenance.json`을 고칠 수 있으므로 runner는 시작 직후 사본을 git 밖에 두고 `--provenance`로 넘긴다(시험이 위조 사례를 고정).
- **`verbatim`**: 바이트 동일, Rust 토큰 열 동일(주석·공백 무시), 데이터 파일은 JSON 값 또는 공백 정규화 텍스트 동일.
- **`renamed_copy`**(Rust): 식별자→`I`, 리터럴→`L`, `use` 항목 제거 후 8-토큰 shingle. 금지 원본 shingle 중 starter의 나머지 소스(엔진 API 관용구)와 **다른 금지 원본에도 있는 것**(형제 템플릿 Delivery/Switchboard는 서로 약 55% 겹침)을 뺀 고유 부분을, 작성 Rust 전체(여러 파일로 나눠도 합집합)가 50% 이상 덮으면 실패. 고유 shingle이 40개 미만인 원본(`bin/bundle.rs`·`bin/editor.rs`)은 verbatim만 본다.
- **보정(2026-12-21)**: 선언 식별자를 모두 바꾸고 주석을 지운 사본은 해당 원본 1.00, 다른 원본 0.00. 같은 API로 처음부터 쓴 배달 게임(시험의 `INDEPENDENT`)은 최대 0.18(`delivery.rs`). 금지 원본끼리는 고유 부분 정의상 0.
- **경고만**: 작성 Rust가 `delivery::`·`switchboard::`를 부르면 `names_fixture_module` 경고. 그 fixture를 실제로 플레이어가 돌리는지는 행동 oracle이 정한다.
- **한계**: 로직 일부만 베끼고 나머지를 새로 쓰면 50% 아래로 내려갈 수 있다. 구조를 바꾼 의미상 복제(제어 흐름 재배열)는 잡지 못한다. 정답 복사를 막는 1차 걸림망이지 행동 판정을 대신하지 않는다.

## 실행 원장 (git 밖 원본 기록)

`python3 tools/game_suite_ledger.py init --root DIR` → `event --root DIR --run RUN_ID --state STATE [--cause CLASS] [--note ...] [--evidence FILE ...]` → `summary`/`verify` (exit 0 정상, 1 규칙 위반·위조, 2 입력 오류). 시험: `python3 -B -m unittest tools.test_game_suite_ledger`(13개, CI `golden`).

- **git 밖 강제**: `DIR`(없으면 가장 가까운 상위 폴더)가 git 작업 트리 안이면 `init`이 거절한다. 원장 `ledger.json`에 suite digest·소스 커밋·모델 칸·9회 계획을 적는다. 같은 `DIR`을 다시 `init`할 수 없다(측정 1회 = 원장 1개).
- **상태와 원인 분리**: 상태는 `started → (aborted → resumed)* → succeeded|failed`. `aborted`·`failed`에만 설계 §3 실패 분류를 `--cause`로 붙인다. 끝난 실행에는 더 쓸 수 없다. 중단 후 성공해도 중단 이력(`aborts`, `segments`)이 남는다. 시작조차 못 한 실행은 바로 `failed`로 적을 수 있다.
- **판정**: 마지막이 `succeeded`이고 `human_intervention` 원인이 0회일 때만 성공. 개입이 있었으면 성공 후에도 `human_intervention` 실패. 기록이 없거나 진행·중단 상태로 끝난 실행은 `not_started_or_unresolved`. 분모는 늘 9다.
- **증거·위조 검출**: `--evidence` 파일은 `runs/<task>/s<seed>/evidence/`로 복사하고 SHA-256을 이벤트에 적는다. 이벤트 파일은 이전 이벤트 해시를 잇는 체인이라 줄 수정·삭제·증거 사본 변경을 `summary`/`verify`가 잡는다(같은 계정 사용자의 전체 재작성까지 막지는 않는다. OS 격리가 아님).
- **북극성 여부**: 승인 전 suite(`frozen-unmeasured`)로 만든 원장은 `counts_toward_success_rate: false`인 리허설이다.

## 러너 (runner 소유 단계)

`python3 tools/game_suite_runner.py --ledger DIR --run RUN_ID --work DIR --author CMD --player CMD [--probe CMD] [--engine PINNED] [--wall-seconds N]` (exit 0 oracle 통과 또는 oracle 없음, 1 실패, 2 시작 전 거절, 3 oracle 판정 불가). 시험: `python3 -B -m unittest tools.test_game_suite_runner`(14개, CI `golden`, bootstrap·cargo는 가짜로 바꿔 모델·네트워크·Rust 빌드 없이 돈다).

- **준비(시계 밖, 개입 아님)**: 작업 폴더가 git 안이면 거절. 고정 엔진(`27e53b3`)을 `git archive`로 `WORK/engine`에 꺼내고(`--engine`으로 줄 수 있음), 빈 `WORK/<task>/s<seed>/project`에 bootstrap, `provenance.json` 사본과 프롬프트를 `runner/`에 둔다. 고정 엔진의 `Cargo.lock`을 프로젝트에 씨앗으로 넣고 그 해시를 러너 사본 기준선에 더한다(아래 리허설 참고).
- **시계(실행당 하나의 마감, 기본 suite 3600초, `--wall-seconds`로 줄이기만 가능)**: ① `--author` 명령(모델 adapter 자리, 프로젝트 폴더에서 `ORR_SUITE_PROJECT/SEED/TASK/PROMPT_FILE/REQUESTS_FILE` 환경 변수와 함께) ② 복사 금지 판정(러너 사본 기준) ③ 새 target 폴더로 `cargo build --release` ④ `--player` 명령(최대 300초, exit 0이어야 함). 각 단계는 자기 프로세스 그룹에서 돌고 마감에 그룹째 죽인다.
- **분류**: 시간 초과 또는 adapter가 적은 요청 수 > 300 → `budget_exceeded`, adapter 비정상 종료 → `infrastructure_abort`, 복사 → `requirement_or_game_logic`, 빌드 실패 → `authoring_or_compile`, 플레이어 없음·실패 → `input_view_or_delivery`. 실패는 원장에 `failed`로 적는다.
- **결과**: 네 단계를 통과하면 시계를 멈추고 행동 oracle(아래)을 돌린다. pass → `succeeded`, fail → `failed`와 그 분류, inconclusive → `aborted` + `not_started_or_unresolved`(exit 3). oracle이 없는 과제는 `oracle_pending`으로 남는다(지금은 세 과제 모두 oracle이 있다). 단계별 exit·시간·로그 끝 4KB와 oracle 보고서를 담은 `runner-report.json`을 증거로 붙인다. 한 실행은 한 번만 돈다(이벤트가 있으면 거절).

### 첫 리허설 (2026-12-21, 4코어 리눅스 컨테이너)

`delivery/s1101`, `--author true`(아무것도 쓰지 않음), `--player '{target}/release/player delivery scenes/delivery.scene.yaml'`(bootstrap의 headless player).

- **lock 없이**: 깨끗한 bootstrap 프로젝트가 144초 만에 `authoring_or_compile`로 실패했다. lock이 없으니 Cargo가 오늘 최신 `h3`·`h3-webtransport`를 골랐고 고정 엔진의 `orr_net`(`wt.rs`)이 오류 58개로 컴파일되지 않았다. 에이전트가 아무것도 안 해도 실패하는 출발점이라, 고정 엔진 lock을 씨앗으로 넣게 고쳤다.
- **lock 씨앗 후**: 준비 0.4초, 복사 판정 0.3초(작성 파일 0개, pass), 새 target `cargo build --release` **263초**(user 15분 51초), player 0.003초 exit 0(`tick=60 checksum=5ccac9cb212b21ef outcome=running`). 원장 요약 `0/9`, 이 실행은 `not_started_or_unresolved`(oracle 대기), `counts_toward_success_rate: false`.
- 뜻: 빈 프로젝트의 깨끗한 release 빌드만으로 실행 예산 3600초의 약 7%를 쓴다. 이 숫자는 모델 작성 시간·반복 빌드를 포함하지 않는다. 기본 기능(`editor`)까지 빌드하므로 player만 빌드하면 줄어들 수 있다.

## 행동 oracle (과제 3개)

`python3 tools/game_suite_oracle.py --task delivery|switch_puzzle|action --seed N -- PLAYER` (exit 0 pass, 1 fail, 2 입력 오류, 3 판정 불가). 시험: `python3 -B -m unittest tools.test_game_suite_oracle`(15개, CI `golden`).

- **관찰 계약**: `tools/game_suite/probe-contract-<과제>-v1.txt`(SHA-256 고정). 완성된 `target/release/player`가 `--probe --seed N`으로 뜨고 한 줄 JSON으로 `step`(키 이름, 1틱)·`save`·`load`·`quit`를 받아 tick·Frame checksum·과제 상태를 답한다. 동결 프롬프트는 한 글자도 바꾸지 않고, 러너가 계약을 두 번째 파일(`ORR_SUITE_CONTRACT_FILE`, `{contract_file}`)로 작성 명령에 준다. 모델 adapter는 프롬프트와 계약을 **둘 다** 보내야 한다.
- **조작**: 맵을 미리 알지 못한다. 관찰한 위치로 직진하고, 벽에 막히면 게임 자신의 저장/불러오기로 길을 탐색한다. 찾은 승리 입력은 새 프로세스에서 tick 0부터 불러오기 없이 다시 돌려 판정한다.
- **판정**: 공통 5개(`builds`는 러너)와 과제별 5개. 하나라도 어기면 fail과 그 id. 목적지에 갈 수 없거나 시간(600초, 작성 시계 밖)이 다 되면 게임 탓으로 돌리지 않고 `inconclusive`.
- **거짓 보고 걸림망**: tick +1, 배달 수와 화물 상태 일치, 같은 checksum이 서로 다른 상태를 가리키면 실패. 게임이 보고하는 값 자체는 믿는다.
- **스위치 퍼즐**: 정답 조합은 관찰에 넣지 않는다. oracle이 스위치 3개의 8가지 조합을 모두 돌아 문이 정확히 하나에서만 열리고 벗어나면 닫히는지 보고, 세 시드의 조합이 모두 켜짐·모두 꺼짐이 아닌지 확인한다. 열린 문으로 나간 같은 걸음을 문을 닫고 다시 걸어 막히는지, Space가 바로 앞 스위치 하나만 누를 때마다 한 번 바꾸고 2칸 이상 떨어지면 아무것도 바꾸지 않는지, 함정 뒤 이동·Space가 무시되는지도 본다. 바로 앞에서 Space가 듣지 않거나 열린 문이 막으면 게임 실패, 그냥 갈 수 없으면 판정 불가다.
- **액션**: 짧은 이동과 공격을 저장/불러오기로 이어 붙여 이기는 입력을 찾는다. 두 행동의 독립과 쿨다운은 같은 순간을 키를 누른 쪽과 안 누른 쪽으로 두 번 돌려 비교한다. 대시가 걷기보다 멀리 가는지, 쿨다운 중 K가 아무것도 바꾸지 않는지, 쿨다운 중에도 다른 행동이 듣고 실제로 적이 맞는지 본다. 체력은 접촉 하나에 1만 줄어야 하며, 적이 하나만 남은 순간에서 한 번 더 확인한다. 이기는 입력을 못 찾으면 판정 불가다. 다만 바로 앞의 적을 12번 이상 쳐도 한 번도 맞지 않으면 `enemy_hp` 실패다.
- **한계**: 화면(HUD 숫자, 승리 화면)과 창 실행, WASD, 배달 지점에서 떨어진 곳의 배달은 보지 않는다. 퍼즐에서는 스위치를 등지고 누른 Space와, 클리어 뒤 입력을 판정하지 않는다. 액션에서는 시드마다 적 위치가 다른지(동결 수용 기준에 없음), 쿨다운 끝 2틱의 어긋남, 적이 늘 겹쳐 같이 쓰러지는 게임의 마지막 적 접촉을 판정하지 않는다. 계약이 실제 창 플레이와 같은 코드를 쓰는지도 확인하지 못한다.

### oracle 리허설 (2026-12-21, 4코어 리눅스, 모델 없음)

고정 엔진 위에 이 세션이 직접 쓴 작은 배달 게임(벽 있음, 틱당 1/8칸)으로 돌렸다. **무개입 성공률이 아니다**(원장 `counts_toward_success_rate: false`). 게임 소스는 정답이 되지 않게 git에 넣지 않았다.

- 전체 경로 `delivery/s3303`: 복사 판정 pass(작성 파일 3개), 새 target 빌드 204초, oracle 10개 모두 pass, 1.5초, 원장 `succeeded`.
- 같은 게임을 oracle만으로 판정: 시드 1101·2202·3303 모두 pass, 0.8–1.2초, 승리 입력 1019–1132틱.
- 앞선 두 실행(`s1101`, `s2202`)은 리허설 게임의 컴파일 오류로 `authoring_or_compile` 실패였고 원장에 그대로 남겼다.
- 첫 판정은 세 시드 모두 `inconclusive`였다. 느린 게임에서 길 탐색이 예산을 다 썼다. 직진 재시도를 줄여 고치고 같은 속도를 시험에 넣었다.

**스위치 퍼즐 (2026-12-22, 같은 방식, 모델 없음, 게임 소스는 git 밖)**: 한 칸 폭 복도 미로, 틱당 1/8칸.

- 전체 경로 `switch_puzzle/s2202`: 복사 판정 pass(작성 파일 3개), 새 target 빌드 237초, oracle 10개 모두 pass, 4.7초. oracle만으로는 시드 3개 모두 pass, 약 3.6초, 승리 입력 383–409틱.
- 첫 맵은 함정이 출구로 가는 유일한 칸을 막은 작성 실수였고, oracle은 세 시드 모두 `inconclusive`("could not reach the open door")로 두었다. 실제로 깰 수 없는 게임도 자동으로 `failed`가 되지는 않으므로 판정 불가는 사람이 이유를 봐야 한다.
- `s1101`은 리허설 소스의 컴파일 오류를 알고 중간에 멈춰 원장에 `started`(미해결)로 남았다.

**액션 (2026-12-22, 같은 방식, 모델 없음, 게임 소스는 git 밖)**: 벽 없는 경기장, 닿으면 튕겨 나는 적 4마리, 대시 쿨다운 90틱.

- 전체 경로 `action/s2202`: 복사 판정 pass(작성 파일 3개), 새 target 빌드 271초(같은 때 다른 시험도 돌고 있었다), oracle 10개 모두 pass, 0.5초, 원장 `succeeded`(리허설이라 성공률에 들지 않는다).
- oracle만으로는 시드 3개 모두 pass, 0.4–0.6초, 승리 입력 217–233틱.
- 첫 판정은 `s2202`를 `damage_and_lose`로 잘못 떨어뜨렸다. 튕겨 난 적에게 10틱 안에 다시 부딪친 것을 접촉 하나의 이중 피해로 셌다. 떨어졌다 다시 닿으면 새 접촉으로 세게 고치고 시험에 넣었다.

## 아직 없는 것 (#620)

- 소유자 승인: provider·모델·버전, token/비용 상한, 외부 업로드 범위
- 실제 모델 adapter와 격리(별도 계정/샌드박스). 러너는 wall 마감과 adapter가 스스로 적은 요청 수만 강제하며, 요청 수를 독립적으로 세지 않는다
