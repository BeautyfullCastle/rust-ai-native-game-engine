# 시스템별 실행 시간 (`orr profile`)

플레이 세션에서 어느 시스템이 시간을 쓰는지 봅니다. 기본은 꺼짐입니다.

```sh
orr profile on        # 켜기 (표본 없이 시작)
orr sim step 120      # 또는 orr sim play
orr profile           # 표 보기, --json이면 나노초와 틱마다의 합계
orr profile off       # 끄기 (모은 표본은 계속 읽을 수 있음)
```

최근 120틱의 마지막 값·평균·p95·최대를 시스템별로, 그리고 모든 시스템의 합으로 보여 줍니다. 켜 둔 설정은 다음 플레이 세션에도 이어지고, 표본은 세션마다 새로 시작합니다.

## ERP

| 메서드 | 권한 | 하는 일 |
|---|---|---|
| `sim.profile` | `read` | 표본 읽기. 값은 모두 정수 나노초 |
| `sim.profile_set { enabled }` | `sim_control` | 켜고 끄기 |

## 읽을 때 알아 둘 것

- 한 시스템의 시간에는 그 시스템이 예약한 명령(`Commands`)을 적용하는 시간이 들어갑니다.
- "all systems"는 시스템 시간의 합입니다. 체크섬, 프레임 보관, 리플레이 기록은 들어가지 않습니다.
- 과거 틱으로 이동(`orr sim seek`)하며 다시 계산한 틱도 표본에 들어갑니다. 검증(`orr verify`)은 따로 돌므로 들어가지 않습니다.
- `fn_systems`로 만든 시스템은 이름이 함수 타입뿐이라 `(plain function)`으로 나옵니다. 앞의 번호가 `Game::systems`의 순서입니다. 이름이 필요하면 `System`을 직접 구현합니다.
- 중계 서버에 붙은 호스트(`--join`)에서는 쓸 수 없습니다.

## 결정론

`orr_sim`에는 시계가 없습니다. `StepObserver`가 시스템이 끝날 때마다 번호와 이름만 받고, 시간은 `orr_remote`가 잽니다. 관찰자는 `Frame`·입력·이벤트를 볼 수 없어서 켜도 체크섬이 같습니다(`orr_session/tests/step_observer.rs`, `orr_remote/tests/profile.rs`).
