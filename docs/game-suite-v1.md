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

## 아직 없는 것 (#620)

- 소유자 승인: provider·모델·버전, token/비용 상한, 외부 업로드 범위
- 과제별 독립 oracle 구현: JSON의 `check` 문장은 사람이 읽는 판정 기준일 뿐 아직 실행 코드가 없다(복사 금지 판정만 아래처럼 있다)
- 소스 작성→`cargo build`→player 실행을 runner가 소유하는 protocol 확장, 실제 모델 adapter, 격리, 예산 강제(원장은 기록만 하고 wall·requests를 재지는 않는다)
