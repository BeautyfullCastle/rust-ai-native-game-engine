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

## 아직 없는 것 (#620)

- 소유자 승인: provider·모델·버전, token/비용 상한, 외부 업로드 범위
- 과제별 독립 oracle 구현: JSON의 `check` 문장은 사람이 읽는 판정 기준일 뿐 아직 실행 코드가 없다. 복사 금지 판정(원본과의 해시·구조 비교)도 없다
- 소스 작성→`cargo build`→player 실행을 runner가 소유하는 protocol 확장, 실제 모델 adapter, 격리, 예산 강제, git 밖 원본 기록
