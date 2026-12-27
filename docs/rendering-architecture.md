# 렌더링 구조: 씬 컴포넌트에서 화면까지

갱신: 2026-11-14. 관련 이슈: [#101](https://github.com/BeautyfullCastle/rust-ai-native-game-engine/issues/101) (HDR·조명·프로브), [#102](https://github.com/BeautyfullCastle/rust-ai-native-game-engine/issues/102) (지형).

이 문서는 렌더링 기능을 엔진 사용자가 어떻게 켜고 끄고 설정하는지 정한다. 원칙은 하나다. **씬에 보이는 것과 보이는 방식은 모두 씬 데이터다.** 조명, 렌더 레이어, 환경광, 후처리는 엔티티의 컴포넌트나 씬 싱글턴으로 존재한다. 그래서 씬 파일에 저장되고, 에디터 인스펙터와 `orr` 명령으로 같은 방식으로 고치며, 실행 취소된다.

## 1. 지금 되는 것 (1단계)

### 1.1 데이터 흐름

```mermaid
flowchart LR
    A["씬 파일 (YAML)<br/>orr_gfx::Light 등"] -->|bake| B["시뮬 Frame<br/>고정소수점 컴포넌트"]
    E["에디터 인스펙터<br/>orr 명령"] -->|world.patch / world.spawn| B
    B -->|FrameView, 읽기만| C["orr_gfx_view::scene_look<br/>고정소수점 → f32"]
    C --> D["RenderList3D<br/>Lighting + SceneLights"]
    D --> F["orr_render<br/>Renderer3D / ImportedSceneRenderer"]
    F --> G["화면"]
```

- 시뮬레이션 크레이트는 그리지 않는다. 뷰는 시뮬을 읽기만 한다. 설계 v1 §1.3의 경계를 그대로 지킨다.
- 컴포넌트 값은 고정소수점이다. 시뮬 시스템이 값을 바꿀 수 있다(깜빡이는 등, 낮밤 주기). 그래서 롤백·리플레이·체크섬에 들어간다.
- f32 변환은 `orr_gfx_view` 한 곳에서만 일어난다.

### 1.2 컴포넌트와 싱글턴 (`crates/orr_gfx`)

| 이름 | 종류 | 필드 | 의미 |
|---|---|---|---|
| `orr_gfx::Transform3` | 컴포넌트 | `position`, `rotation`(도, pitch·yaw·roll), `scale` | 물리 바디가 없는 엔티티(조명, 표지)의 위치. 바디가 있으면 바디가 위치를 정한다. |
| `orr_gfx::Light` | 컴포넌트 | `kind`(directional·point·spot), `color`, `intensity`, `range`, `inner_angle`, `outer_angle`, `enabled`, `cast_shadows`, `shadow_strength`, `shadow_range`, `layers` | 엔티티에 붙는 조명. 위치와 방향은 엔티티의 바디나 `Transform3`에서 온다. |
| `orr_gfx::RenderLayers` | 컴포넌트 | `layers`(8비트 마스크) | 엔티티가 그려지는 레이어. 없으면 기본 레이어(1번)다. |
| `orr_gfx::Environment` | 싱글턴 | `sky_color`, `ground_color`, `ambient` | 하늘·지면 반구 환경광. 기본값 그대로면 게임의 기본 환경광을 쓴다. |
| `orr_gfx::PostProcess` | 싱글턴 | `exposure`, `tone_mapping`(clamp·aces), `effects`(효과 8칸, 1.9절) | 최종 화면 처리. |
| `orr_gfx::Camera`, `Terrain`, `Water`, `Scatter` | 컴포넌트 | 1.8, 1.10, 1.12절 | 카메라, 지형, 수면, 식생 배치. |
| `orr_gfx::Decal` | 컴포넌트 | 1.19절 | 표면에 투영하는 얼룩, 그을음, 페인트. |
| `orr_gfx::Sky` | 싱글턴 | 1.12절 | 하늘, 안개, 바람. |

규칙:

- 씬에 `Light`가 하나라도 있으면 그 조명들만 씬을 비춘다. 게임의 기본 태양은 꺼진다.
- 켜진 첫 번째 directional 조명이 씬의 태양이다. 그림자는 태양만 만든다. `cast_shadows`가 꺼져 있으면 태양도 그림자를 만들지 않는다.
- 태양 외의 조명은 한 프레임에 최대 8개다(`orr_render::MAX_SCENE_LIGHTS`). 넘친 조명은 그리지 않고 개수를 센다(`SceneLook::dropped_lights`).
- 조명은 자기 `layers`와 겹치는 레이어의 엔티티만 비춘다. 태양도 마찬가지다.
- 레이어가 하나도 없는 조명은 아무것도 비추지 않는다. 레이어가 하나도 없는 엔티티는 기본 레이어에 그려진다.
- 꺼진 조명과 세기 0인 조명은 빛을 주지 않는다. 에디터에는 회색 표지로 남는다.
- 시뮬 시스템은 범위 밖 값을 쓸 수 있다. 뷰는 렌더러에 넘기기 전에 모든 값을 인스펙터 범위 안으로 맞춘다.
- point·spot 조명은 `range`에서 0이 된다. spot은 `inner_angle`에서 `outer_angle`까지 부드럽게 줄어든다. 확산광만 계산하는 단순화 모델이며 물리 단위가 아니다.

### 1.3 게임에 붙이는 방법

Yard3D가 첫 적용 게임이다(`crates/orr_games/src/yard3d_game.rs`). 다른 게임도 세 줄이면 된다.

```rust
fn register(builder: &mut ComponentRegistryBuilder) {
    // 게임 자신의 타입 등록 뒤에
    orr_gfx::register(builder);
}
fn setup(frame: &mut Frame, config: &Config) {
    // 게임 자신의 초기화 뒤에
    orr_gfx::init(frame);
}
pub fn register_reflect(types: &mut TypeRegistry) {
    orr_gfx::register_reflect(types);
}
```

뷰 쪽은 `orr_gfx_view::scene_look(frame, &게임_기본_조명)`을 부르고 결과를 렌더 목록에 넣는다. 게임이 `orr_gfx` 타입을 등록하지 않았으면 기본 조명을 그대로 돌려주므로, 여러 게임을 그리는 뷰 코드에서도 그대로 부를 수 있다.

타입을 등록하면 등록 목록이 체크섬에 들어가므로 그 게임의 골든 체크섬이 바뀐다. 골든 값을 갱신하고 커밋 메시지에 이유를 쓴다.

### 1.4 에디터와 명령

- 계층 창의 `+ Light` 버튼이 `Transform3`와 point `Light`를 가진 엔티티를 만든다. 이 버튼은 게임이 `orr_gfx::Light`를 등록했을 때만 보인다. 자리는 3D 뷰가 보는 표면 위 4 m다([규칙](editor-yard3d-authoring.md#where-a-new-body-goes)).
- 인스펙터는 리플렉션으로 모든 필드를 그린다. `kind`와 `tone_mapping`은 선택 상자, `layers`는 레이어별 체크박스, `enabled`와 `cast_shadows`는 체크박스다. 어느 엔티티에나 `+ Add component`로 `Light`나 `RenderLayers`를 붙일 수 있다.
- 뷰포트는 조명마다 표지를 그린다. point는 작은 십자, spot은 십자와 방향선, directional은 방향선이다. 태양은 노란색, 꺼진 조명은 회색이고, 선택한 조명의 표지는 굵다.
- 한 프레임 한도를 넘은 조명이 있으면 뷰포트 왼쪽 위에 몇 개가 빛을 주지 않는지 표시한다.
- 씬 싱글턴 `PostProcess`에서 bloom을 켜면 씬에 저장되고, `Edit > Viewport effects` 메뉴의 보기 전용 설정보다 우선한다.
- 에이전트 명령 예:

```powershell
orr spawn --name lamp 'orr_gfx::Transform3={"position":[0,3,0]}' 'orr_gfx::Light={"kind":"spot","range":12}'
orr set lamp orr_gfx::Light.layers='["default","layer3"]' orr_gfx::Light.cast_shadows=true
orr sset orr_gfx::PostProcess.bloom=true orr_gfx::PostProcess.exposure=1.3
```

### 1.5 렌더러 쪽 (`crates/orr_render`)

- `SceneLights`: 태양 외 조명 8개, 태양의 레이어 마스크, 태양 그림자 세기. `RenderList3D::scene_lights`와 `ImportedSceneRenderer::scene_lights`로 전달한다.
- `Material::layers`: 절차적 도형의 렌더 레이어. 가져온 모델(glTF)은 아직 기본 레이어로 고정이다.
- 셰이더 조각 `scene_lights.wgsl`이 절차 도형, 정적 모델, 스키닝 모델 셰이더 셋에 모두 붙는다. 함수는 `scene_lights_diffuse`, `scene_sun_reaches`, `scene_sun_shadow`다.
- 검증: `crates/orr_render/tests/gpu3d.rs`의 조명 테스트 4개가 실제 GPU 픽셀로 범위·원뿔·레이어·합산을 확인한다.

### 1.6 표면 셰이더 (2단계)

게임 개발자가 엔진 코드를 고치지 않고 물체의 표면 모양을 WGSL로 바꾼다.

```mermaid
flowchart LR
    A["shaders/이름.wgsl<br/>fn surface(in) -> Surface"] --> B["SurfaceShader::compile<br/>naga로 CPU 검사"]
    B -->|오류| C["파일의 줄·칸 번호<br/>에디터는 마젠타로 표시"]
    B -->|통과| D["엔진 셰이더와 결합<br/>shade_surface가 조명"]
    E["orr_gfx::Material<br/>shader, values, overrides"] --> D
    D --> F["머티리얼별 파이프라인<br/>그림자 패스에도 참여"]
    D --> G["정적 모델에도 같은 파일<br/>모델 조명 shade_surface"]
```

**규약.** 사용자 파일은 함수 하나를 정의한다.

```wgsl
// @param tint color = 0.9, 0.3, 0.1
// @param stripes float 0.5..20 = 3
fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface(in);
    let band = step(0.5, fract(in.world.y * params.stripes));
    s.albedo = mix(in.color, params.tint, band);
    return s;
}
```

| 이름 | 내용 |
|---|---|
| `SurfaceInput` | `world`(월드 위치), `local`(물체 자체 좌표: 도형은 크기를 곱한 단위 도형, 모델은 메시 정점 위치), `normal`, `uv`(모델 메시의 텍스처 좌표, 도형은 0), `color`(도형은 바닥 체커 포함, 모델은 텍스처 × 재질 색), `roughness`, `metallic`, `emissive`, `time`(호스트 시계의 초. 에디터는 실행 후 경과 시간) |
| `Surface` | `albedo`, `normal`, `roughness`, `metallic`, `emissive` |
| `default_surface(in)` | 셰이더가 없을 때의 모양. 여기서 출발해 바꾼다 |
| `params` | `// @param`으로 선언한 값. 종류는 `float`, `vec2`, `vec3`, `vec4`, `color`. 범위 `최소..최대`와 기본값은 선택. 모두 합쳐 숫자 16개까지 |

- 조명, 태양 그림자, 환경광, 씬 조명과 레이어, 톤 매핑, 출력 인코딩은 엔진(`shade_surface`)이 한다. 기본 머티리얼도 같은 함수를 지난다. 그래서 렌더 경로가 바뀌어도 사용자 셰이더는 그대로 동작한다.
- 셰이더를 쓴 물체도 그림자를 드리운다. 에디터 전체 기능 경로(합성 렌더러)에서도 그려진다.
- **정적 모델(glTF)에도 같은 파일이 적용된다.** 모델이 붙은 엔티티에 `orr_gfx::Material`을 붙이면 된다. 모델은 모델 자신의 조명(`shader_model.wgsl`의 `shade_surface`)으로 밝혀진다. `default_surface(in)`를 그대로 돌려주면 셰이더가 없을 때와 같은 모습이다. 모델의 재질 칸이 금속·거칠기 방식이면 `roughness`와 `metallic`이 반영되고, 기존 확산광 방식이면 반영되지 않는다. 그림자는 메시 자체로 드리우고, 셰이더를 쓴 모델도 공유 태양 그림자를 받는다.
- 한 파일이 도형과 모델 양쪽 엔진 셰이더에 모두 맞아야 한다. 그래서 검사도 두 번 한다. 한쪽에만 있는 엔진 함수를 부르면 오류다.
- 언어는 WGSL이다. 파일은 64 KiB까지다.
- 검사는 렌더러가 쓰는 것과 같은 엔진 셰이더(조명 프로브 기능 포함)를 대상으로 한다.
- 검사로 찾을 수 없는 문제가 있다. 끝나지 않는 반복문(`loop {}`)은 GPU를 멈추게 하므로 반복은 횟수를 정해서 쓴다.
- 매개변수 이름은 WGSL 예약어(`type`, `target` 등)를 쓸 수 없다.

**오류.** `SurfaceShader::compile`이 GPU에 넘기기 전에 naga로 해석과 검증을 한다. 오류는 사용자 파일 기준 줄과 칸으로 보고한다. 예: `shaders/stripes.wgsl line 7, column 14: no definition in scope for identifier: 'band2'`. 함수 모양이 규약과 다르면 규약을 함께 알려 준다. naga가 위치를 주지 않는 오류는 줄 번호 없이 보고한다.

**씬 데이터.** `orr_gfx::Material` 컴포넌트:

| 필드 | 의미 |
|---|---|
| `shader` | 셰이더 이름(텍스트, 48바이트까지). 에디터는 씬 파일 옆 `shaders/<이름>.wgsl`을 읽는다 |
| `values` | 매개변수 숫자 16개, 셰이더가 선언한 순서 |
| `overrides` | 비트 i가 켜져 있으면 `values[i]`를 쓰고, 꺼져 있으면 셰이더의 기본값을 쓴다. 그래서 새 머티리얼과 셰이더를 바꾼 머티리얼은 셰이더의 기본 모양으로 시작한다 |

이 컴포넌트를 위해 리플렉션에 텍스트 필드 종류(`#[reflect(text)]`, `Kind::Text`)를 추가했다. 씬 파일에는 문자열로, 인스펙터에는 입력란으로, `orr` 명령에는 JSON 문자열로 나온다.

**에디터.**

1. 씬 파일 옆 `shaders` 폴더에 `.wgsl` 파일을 둔다. 예제 3개가 `scenes/shaders/`에 있다(`stripes`, `glow_pulse`, `rock`).
2. 엔티티를 선택하고 `+ Add component`에서 `orr_gfx::Material`을 고른다.
3. 머티리얼 칸의 `Shader` 목록에서 셰이더를 고른다. 매개변수가 선언한 이름으로 나온다. 색은 색상 버튼, 범위가 있는 숫자는 슬라이더다.
4. 셰이더 파일을 다른 편집기에서 고쳐 저장하면 0.5초 안에 다시 읽는다. 같은 이름의 셰이더는 GPU 파이프라인 하나를 바꿔 쓴다. 오류가 있으면 인스펙터에 줄 번호와 함께 빨간 글씨로 나오고 물체는 마젠타로 그려진다.
5. `Use the shader's defaults`는 `overrides`를 0으로 되돌린다. 모든 변경은 실행 취소된다.

에이전트 명령 예:

```powershell
orr add box_left orr_gfx::Material '{"shader":"stripes"}'
orr set box_left orr_gfx::Material.values[3]=6 orr_gfx::Material.overrides=8
```

### 1.7 에셋 참조

컴포넌트 필드가 씬 파일 옆의 파일을 가리킬 수 있다. 리플렉션의 텍스트 필드에 에셋 종류를 붙인다.

- 선언: `#[reflect(asset = "heightmap")] pub heightmap: [u8; 128]`. 리플렉션 종류는 `Kind::Text { len, asset: Some("heightmap") }`이다.
- 종류와 확장자는 `orr_reflect::ASSET_KINDS`에 있다: `terrain`(.orrt), `heightmap`(.png), `texture`(.png), `model`(.glb, .gltf), `shader`(.wgsl).
- 값은 씬 폴더 기준의 상대 경로다. 폴더 구분은 `/`이고 `..`과 절대 경로는 거부된다. 확장자도 검사한다. 빈 값은 "없음"이다.
- 인스펙터는 입력란 옆에 `Pick` 목록을 그린다. 목록에는 씬 폴더 아래의 맞는 파일이 4단계 깊이까지 나온다.
- 씬 파일, JSON 스키마, `orr` 명령에서는 문자열이다.

### 1.8 카메라 (`orr_gfx::Camera`)

엔티티의 `Transform3`가 카메라의 위치와 방향을 정한다. 필드는 다음과 같다.
- `fov_y`, `half_height`, `near`, `far`, `projection`(perspective, orthographic)
- `layers`: 카메라가 그리는 렌더 레이어
- `priority`, `active`

활성 카메라 가운데 우선순위가 가장 높은 것이 씬의 주 카메라다(`orr_gfx_view::main_camera`). 에디터 툴바의 `Camera view`를 켜면 주 카메라로 본다. 이때 카메라의 레이어에 없는 도형, 모델, 지형은 그려지지 않는다. 하늘, 수면, 식생 배치는 아직 레이어를 보지 않는다.

### 1.9 포스트 효과 목록 (`orr_gfx::PostProcess`)

`PostProcess`는 노출, 톤 매핑, 효과 8칸으로 이루어진다. 각 칸에는 종류, 켜기 여부, 숫자 4개가 있다. 실행 순서는 다음과 같다.

```mermaid
flowchart LR
    A[장면 HDR<br/>upscale이 있으면 축소 크기] --> ST[volumetric_fog → ssr → motion_blur →<br/>depth_of_field → chromatic_aberration]
    ST --> O[주변광 차폐 ssao]
    O --> F[높이 안개<br/>Sky가 켜져 있으면]
    F --> B[bloom, 빛줄기<br/>목록 순서]
    B --> X[자동 노출 측정]
    X --> E[노출 × 톤 매핑<br/>딱 한 번]
    E --> D[색 보정, 비네트, 필름 입자,<br/>툰, 외곽선<br/>목록 순서]
    D --> S[sRGB 인코딩]
    S --> TA[taa: 히스토리와 섞기<br/>upscale이 있으면 대상 크기로 누적]
    TA --> AA[fxaa]
    AA --> U[upscale: taa가 없으면 EASU 확대<br/>RCAS 선명화]
    U --> T[대상]
```

| 종류 | 숫자 |
|---|---|
| `bloom` | threshold, strength, radius, passes |
| `light_shafts` | strength, length (원근 카메라에서만) |
| `auto_exposure` | darkest, brightest, speed, target |
| `color_grade` | saturation, contrast, warmth, tint |
| `vignette` | strength, radius, softness |
| `film_grain` | strength |
| `ssao` | strength (0~2), radius (미터) |
| `toon` | bands (2~8), softness |
| `outline` | thickness (픽셀), sensitivity, darkness |
| `fxaa` | strength |
| `upscale` | scale (0.5~1), sharpness |
| `taa` | blend (0.05~0.5, 새 프레임의 비율) |
| `ssr` | strength, distance (m), thickness (m), floors (0~1) |
| `depth_of_field` | focus (m), range (m), blur (픽셀) |
| `motion_blur` | strength (셔터, 0~2), limit (픽셀) |
| `chromatic_aberration` | strength |
| `volumetric_fog` | density (미터당), anisotropy (0~0.95), distance (m), intensity |

- `ssao`: 깊이에서 위치와 노멀을 복원해 반경 안에서 표면보다 솟은 점을 12개 샘플로 센다. 절반 해상도로 계산하고 최종 패스에서 네 번 샘플해 부드럽게 한다. 장면 색 전체에 곱해지므로 직사광이 비치는 면도 어두워진다(주변광만 분리된 G-buffer가 없음).
- `toon`: 톤 매핑 뒤 밝기를 단계로 나눈다. 색조는 유지한다. 재질별 셰이딩이 아니라 화면 전체에 적용된다.
- `outline`: 눈에서의 거리가 이웃 픽셀과 `sensitivity` 비율 이상 다르면 선을 그린다. 노멀이 꺾이는 면 경계는 잡지 않는다.
- `fxaa`: 톤 매핑과 효과가 끝난 그림에 적용한다.
- `upscale`: 장면, 깊이, 등록된 렌더 패스, 입자를 `scale` 크기로 그리고 마지막에 대상 크기로 키운다. 확대는 AMD FSR 1의 EASU 방식(엣지 방향으로 늘인 Lanczos 근사 12탭, 가까운 4텍셀로 링잉 제한), 선명화는 RCAS 방식이다. AMD 원본 코드를 그대로 옮긴 것이 아니라 같은 수식을 WGSL로 다시 쓴 것이다. 후처리가 꺼져 있으면 축소하지 않는다.
- `taa`: 켜져 있으면 매 프레임 투영 행렬을 Halton(2, 3) 16개 순서로 서브픽셀만큼 옮긴다(지터). 장면 배치, 등록된 패스가 모두 같은 행렬로 그린다. 표시 단계에서 현재 그림을 지터만큼 되돌려 읽고, 각 픽셀의 이전 위치를 찾아 히스토리를 읽는다. 이전 위치는 그 픽셀에 그려진 물체의 움직임 벡터(아래)로 찾는다. 움직임 벡터가 없는 픽셀(하늘, 등록된 렌더 패스, 입자)은 깊이와 이전 프레임의 카메라 행렬로 찾는다. 히스토리는 현재 3×3 이웃의 최소·최대 범위로 제한해서 가려졌다 드러난 곳에 잔상이 남지 않게 한다. 히스토리 크기가 바뀌거나 첫 프레임이면 현재 그림만 쓴다.
- 움직임 벡터: `taa`나 `motion_blur`가 켜져 있을 때만 불투명 지오메트리를 한 번 더 그려 `Rgba16Float` 타깃(장면 크기)에 쓴다. `rg`는 현재와 이전 프레임의 화면 좌표 차이(지터 없는 행렬로 계산), `a`는 그려졌다는 표시(1)다. 두 효과가 모두 꺼져 있으면 타깃도 패스도 없고 그림은 이전과 같다. 이 패스는 장면 깊이로 깊이 테스트만 하므로 가려진 부분에는 쓰이지 않는다. 각 배치가 이전 프레임의 위치를 직접 들고 있다.
  - 절차 도형(구, 상자, 캡슐, 평면): 이전 프레임의 인스턴스 목록.
  - 정적 모델 인스턴스: 그리기마다 이전 월드 행렬.
  - 스키닝 모델: 이전 월드 행렬과 이전 관절 팔레트. 관절이 움직인 만큼도 벡터에 들어간다.
  - 인스턴스는 배치 안의 순서로 이전 프레임과 짝지운다. 배치가 바로 전 프레임에도 그려졌고 인스턴스 수가 같을 때만 이전 위치를 믿는다. 아니면(첫 프레임, 새로 생김, 수가 바뀜, 배치가 한 프레임 빠짐) 그 배치는 한 프레임 동안 이전 위치를 현재 위치로 두어 카메라 움직임만 남긴다. 그래서 새로 생기거나 순간이동한 물체에 줄무늬가 번지지 않는다.
- `volumetric_fog`: 시선을 따라 24단계 걸으며 각 점이 해 그림자 캐스케이드에서 빛을 받는지 보고, 받은 빛을 Henyey-Greenstein 위상 함수로 눈 쪽으로 산란시킨다. 앞쪽 안개만큼 뒤의 장면은 흐려진다. 그래서 틈으로 들어오는 빛줄기와 그늘진 공기가 생긴다. 해 그림자가 없는 프레임은 안개가 고르게 빛난다. `light_shafts`(화면 공간에서 하늘이 보이는지만 봄)와 달리 실제 그림자를 따른다. 해 하나만 산란시킨다(스포트·점광원은 아님).
- 장면 단계 효과(`volumetric_fog`, `ssr`, `motion_blur`, `depth_of_field`, `chromatic_aberration`)는 톤 매핑 전의 HDR 장면에 이 순서로 적용되고, 결과가 최종 패스의 입력이 된다. 두 장의 버퍼를 번갈아 쓴다.
- `ssr`: 깊이로 복원한 노멀로 시선을 반사해 화면 공간에서 32단계 추적한다. 반사 광선이 지나간 장면 점이 `thickness` 안쪽에 있으면 그 색을 섞는다. 비스듬히 볼수록(프레넬) 강하고, 화면 가장자리와 먼 단계에서 약해진다. G-buffer에 재질 거칠기가 없어서 모든 불투명 면이 같은 세기로 반사한다. `floors`로 위를 향한 면만 고른다. 물처럼 깊이를 쓰지 않는 투명한 면은 반사하지 않는다(물 셰이더가 하늘 반사를 따로 그린다). 화면 밖의 것은 반사하지 못한다.
- `motion_blur`: 픽셀이 화면에서 움직인 양을 구해 그 방향으로 12번 샘플한다. 움직인 양은 `taa`와 같은 움직임 벡터에서 읽으므로 움직이는 물체도 자기 움직임대로 흐려진다. 움직임 벡터가 없는 픽셀은 깊이와 이전 프레임의 카메라 행렬로 구한 카메라 움직임만 쓴다. 첫 프레임과 효과를 켠 직후 프레임은 흐리지 않는다.
- `depth_of_field`: 초점 거리에서 `range`의 절반보다 먼 정도에 비례해 흐림 반경을 정하고, 원반 16개 샘플로 모은다. 초점이 맞은 앞쪽 물체가 뒤의 흐린 배경에 번지지 않게 한다. 반대 방향(흐린 앞쪽이 선명한 뒤쪽을 덮는 것)은 근사다.
- `chromatic_aberration`: 화면 가운데에서 멀수록 빨강을 바깥, 파랑을 안쪽에서 읽는다.
- `taa`와 `upscale`을 함께 켜면 히스토리를 대상 크기로 둔다. 축소된 장면이 프레임마다 다른 서브픽셀을 채우므로 여러 프레임에 걸쳐 대상 해상도의 그림이 모인다(FSR 2 계열의 시간 누적 업스케일). 이때 EASU는 쓰지 않고 RCAS로 선명하게 한다.

- 범위는 `orr_gfx::effect_params`에 있다. 인스펙터는 이 범위로 이름 붙은 슬라이더를 그린다. 효과 추가, 켜기와 끄기, 위아래 이동, 제거도 인스펙터에서 한다.
- 렌더러 쪽 형식은 `orr_render::ScreenEffect`이고, `PostProcessSettings::effects`에 들어간다. 효과 칸이 모두 비어 있으면 예전 bloom 체인이 그대로 돈다.
- 노출과 톤 매핑은 구조상 한 번만 일어난다. 그래서 감마나 톤 매핑이 두 번 적용될 수 없다.

### 1.9.1 노멀 맵

표면 셰이더는 `normal_map(in, texel, strength)`로 노멀 맵을 적용한다. `texel`은 노멀 맵 이미지에서 읽은 색(평평하면 0.5, 0.5, 1), `strength`는 0이면 원래 노멀, 1이면 그림 그대로다. 탄젠트는 화면에서 위치와 텍스처 좌표가 바뀌는 비율로 계산하므로 메시에 탄젠트 데이터가 필요 없다. 텍스처 좌표가 없는 절차 도형은 원래 노멀을 유지한다. 화면 미분을 쓰므로 이웃 픽셀끼리 다른 분기 안에서 부르지 않는다.

```wgsl
// @texture bumps data = 0.5, 0.5, 1, 1
fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface(in);
    s.normal = normal_map(in, bumps(in.uv * 4.0).rgb, 1.0);
    return s;
}
```

### 1.10 터레인 (`orr_gfx::Terrain`)

- 필드: `heightmap`(PNG 에셋, 8 또는 16비트 회색조), `size`(x, z 미터), `height`(흰색의 높이), `resolution`(한 변의 격자 점, 최대 352), `cast_shadows`.
- `Transform3`의 위치가 지형의 중심이다.
- 뷰 쪽(`orr_gfx_view::terrain_mesh`)이 높이맵을 부드러운 법선의 격자 메시로 만든다. 이 메시는 일반 정적 모델로 그려진다. 그래서 그림자를 드리우고 받으며, 씬 조명과 레이어가 적용된다. 같은 엔티티의 `Material`(표면 셰이더)이 지형의 모습을 정한다.
- 경사와 노이즈로 풀, 숲 바닥, 바위를 섞는 셰이더 예제가 `scenes/forest_valley/shaders/terrain.wgsl`에 있다.
- 에디터는 높이맵 파일이 바뀌면 메시를 다시 만든다. 문제가 있으면 뷰포트 아래에 빨간 글씨로 보인다.
- 충돌은 지금처럼 게임의 지형 데이터(`.orrt`)가 맡는다. 이 컴포넌트는 그리기만 한다.

### 1.11 렌더 패스 등록 (`orr_render::RenderPass`)

게임이나 도구가 `ImportedSceneRenderer::add_pass`로 자기 패스를 넣는다. 프레임은 고정된 단계로 돈다.

| 단계 | 그리는 곳 |
|---|---|
| `Shadow` | 공유 태양 그림자 맵. 엔진 캐스터 다음에 그린다 |
| `Opaque` | 장면 색과 깊이. 엔진 배치 다음에 그린다 |
| `Sky` | 불투명한 것을 모두 그린 다음. 먼 평면의 하늘은 빈 곳만 채운다 |
| `Transparent` | 입자와 후처리 앞. 깊이는 유지된다 |

- 패스는 매 프레임 `PassFrame`을 받는다. 여기에는 카메라와 조명, 크기와 형식, 그리고 그림자 맵(뷰, 비교 샘플러, 빛 행렬, 매개변수)이 들어 있다. 패스는 `prepare`에서 버퍼를 쓰고, 단계마다 `encode`로 그린다.
- 주인은 `pass_mut::<T>()`로 패스에 다시 접근해 그릴 내용을 바꾼다. 렌더러 하나에 패스는 16개까지 들어간다.

### 1.12 야외 장면: 하늘, 물, 식생

- `orr_gfx::Sky`(싱글턴): 하늘 밝기, 해 주변 빛, 구름 양과 속도, 높이 안개(밀도, 높이에 따른 감소, 기준 높이, 옅은 안개), 바람. `enabled`가 켜져 있으면 다음이 그려진다.
  - 하늘: 해와 구름 포함.
  - 높이 안개: 후처리에서 깊이로 모든 물체에 똑같이 적용된다.
  - 바람: 나무와 풀이 흔들린다.
- `orr_gfx::Water`(컴포넌트): 엔티티 위치를 중심으로 한 수평 수면이다. 크기, 깊은 물의 색, 맑기, 물결, 흐름, 반짝임을 정한다. `terrain`에 지형 엔티티를 지정하면 그 지형의 높이로 깊이를 계산한다. 그러면 얕은 곳은 맑고 깊은 곳은 물의 색이 된다. 수면은 지형보다 낮은 곳에만 보인다.
- `orr_gfx::Scatter`(컴포넌트): 지형 위 영역에 침엽수, 활엽수, 바위, 풀을 퍼뜨린다. 영역, 높이 범위, 최대 경사, 크기 범위, 개수, 시드, 그림자 여부를 정한다. 같은 시드는 항상 같은 배치를 준다. 물 아래에는 아무것도 놓이지 않는다.
- `orr_gfx::Light::shadow_range`: 태양 그림자 영역의 반경이다. 0이 아니면 그림자 영역이 매 프레임 시점 앞으로 따라간다.
- 그리는 쪽은 `orr_scenery::passes::OutdoorPass`다. Forest Valley의 하늘, 물, 식생 셰이더를 쓰는 렌더 패스이고, 네 단계에 모두 등록된다. 나무는 공유 그림자 맵에 그림자를 드리우고 그 맵으로 그림자를 받는다. 그래서 지형과 나무가 서로 그림자를 주고받는다. 거리에 따라 세부 단계를 고르고, 시야 밖의 것은 그리지 않는다. 에디터는 `outdoor` 기능에서 이 패스를 뷰포트에 붙인다.

### 1.13 Forest Valley 씬

`scenes/forest_valley/forest_valley.scene.yaml`은 엔진 컴포넌트만으로 된 씬이다. 다음 명령이 생성기로 높이맵과 씬 파일을 만든다.

```powershell
cargo run -p orr_scenery --example forest_valley_scene -- scenes/forest_valley
```

구성은 다음과 같다.
- 계곡 지형 1024 m와 먼 능선 지형 6144 m. 둘 다 `terrain` 표면 셰이더를 쓴다.
- 태양 `Light`(그림자 140 m), `Sky`, `PostProcess` 효과 6개, `Camera`.
- 계곡 웅덩이마다 `Water` 18개.
- `Scatter` 4개: 전나무 9000, 활엽수 2600, 바위 1200, 시점 근처의 풀 20000.

에디터 테스트 `crates/orr_editor/tests/forest_valley_ui.rs`가 이 씬을 열고 카메라 시점으로 그림을 확인한다. `ORR_FOREST_CAPTURE` 환경 변수를 주면 화면을 저장한다.

### 1.15 용 비행 (`orr_games::dragon`)

Forest Valley 위를 동양식 용이 난다. 비행은 시뮬에서 고정소수점으로 계산된다. 그래서 모든 피어에서 같고 리플레이도 된다.

- `orr_games::Dragon`(컴포넌트): 머리 위치, 방향(yaw), 기울기(pitch), 선회 기울기(bank), 속도, 순항·가속 속도, 선회·상승 속도, 지면 여유 높이, 최고 높이, 머무는 영역, 조종하는 플레이어, 머리가 지나간 경로 48점(3틱마다 한 점).
- `orr_games::DragonCamera`(컴포넌트): 같은 엔티티의 `Transform3`를 용의 머리 뒤 위쪽에 두고 머리를 보게 한다. 같은 엔티티의 `orr_gfx::Camera`가 따라서 용을 비춘다.
- `orr_games::DragonGround`(싱글턴): 지면 높이 32×32 격자. 시뮬은 높이맵 파일을 읽지 않으므로 씬 생성기가 이 격자를 써 둔다. 용은 지면 + 여유 높이 아래로 내려가지 않는다.
- 입력: Yard3D 입력(`YardInput::buttons`)의 `DRAGON_*` 비트. 에디터에서는 Play, `Take control`을 누른 뒤 A/D로 선회, W/S로 상승과 하강, E로 가속한다.
- 그리기: `orr_scenery::dragon::DragonPass`가 그림자와 불투명 단계에 등록된 렌더 패스다. 매 프레임 경로를 따라 34 m 몸통을 다시 만든다. 몸통에는 머리, 뿔, 수염, 눈, 갈기, 다리 넷, 꼬리 털이 있다. 비늘, 배 비늘판, 갈기는 패스의 셰이더가 그린다. 몸통은 헤엄치듯 굽이친다. 그림자는 공유 그림자 맵에 드리운다.
- 에디터 테스트 `forest_valley_ui.rs`의 `the_dragon_flies_over_the_valley_with_the_keys_and_the_camera_follows`가 키로 비행을 확인하고 화면을 저장한다.

### 1.16 재질 텍스처와 스키닝 모델

표면 셰이더는 PNG 이미지를 최대 4장 읽는다.

- 셰이더가 `// @texture <이름> <color|data> [= r, g, b, a]` 줄로 텍스처를 선언한다. 선언한 이름이 함수가 된다. `grass(uv)`는 그 이미지를 `uv`에서 읽은 색(vec4)이다.
- `color`는 sRGB 색 이미지이고 선형 색으로 읽힌다. `data`는 0~1 숫자 이미지이고 값 그대로 읽힌다. 네 숫자는 이미지를 고르지 않았을 때 읽히는 값이다. 생략하면 `color`는 흰색, `data`는 0이다.
- 이미지는 0~1 밖에서 반복되고, 화면에서 보이는 크기에 맞는 밉 단계로 걸러진다. 밉 단계는 CPU에서 만든다. 색 이미지는 선형 빛으로 평균한다. 한 변이 홀수이면 다음 단계의 픽셀이 덮는 면적만큼 가중해서 평균하므로 마지막 행과 열도 반영된다.
- `orr_gfx::Material`의 `texture_0`~`texture_3`이 선언 순서대로 각 텍스처의 PNG 경로(씬 폴더 기준)를 가진다. 인스펙터의 재질 칸에서 선언 이름 옆 목록으로 고른다. 파일을 저장하면 다시 읽는다. 읽을 수 없는 이미지는 빨간 글씨로 이유를 보이고 기본값으로 그린다.
- 한 변 최대 2048 픽셀이다.
- 픽셀마다 갈리는 분기 안에서 텍스처를 읽으면 분기 경계에서 밉 단계가 틀릴 수 있다. 분기 밖에서 읽는다.
- RHI(`orr_rhi`)에 밉 단계가 있는 텍스처(`create_texture_mipmapped`, `write_texture_rgba8_mip`)와 반복·밉 샘플러(`SamplerDesc::MATERIAL`, 비등방 8배)가 추가되었다.
- 픽셀 업로드(`Rhi::write_texture_rgba8`, `TextureUpload`)는 RGBA8 선형·sRGB 2D 텍스처만 받고, 크기·데이터 길이·행 간격·영역·사용처·샘플 수가 틀리면 GPU 호출 전에 거부한다(CPU 시험 `orr_rhi` lib). 실제 GPU 확인은 기본 실행에서 건너뛰므로 직접 돌린다. 리눅스에서는 Lavapipe(`mesa-vulkan-drivers`)로 된다(#95):

  ```sh
  export VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json
  cargo test --release -p orr_rhi --test texture_upload -- --ignored --nocapture
  ORR_REQUIRE_GPU=1 cargo test --release -p orr_render --features sprites --test sprites -- --nocapture
  ```

  앞의 것은 업로드→readback과 거부 뒤 픽셀 보존, 밉 단계별 크기를, 뒤의 것은 실제 소비자인 스프라이트 렌더러의 아틀라스 업로드→그리기→readback을 본다(`ORR_REQUIRE_GPU=1`이면 어댑터가 없을 때 건너뛰지 않고 실패).
- 같은 표면 셰이더가 스키닝(애니메이션) 모델에도 적용된다(`SkinnedModelRenderer::add_surface`, `set_instance_surfaces`). 셰이더 검사는 도형, 정적 모델, 스키닝 모델 세 엔진 모두에 대해 한다. `local`은 바인드 포즈의 정점 위치다.
- Forest Valley 지형은 풀(`textures/grass.png`)과 바위(`textures/rock.png`) 디테일 이미지를 쓴다. 바위는 세 평면에 투영해 섞으므로 절벽에서 늘어나지 않는다. 생성기가 두 이미지를 반복되게 만든다.

### 1.17 캐스케이드 그림자

해 그림자는 공유 그림자 맵(2048²) 한 장에 최대 네 단계(캐스케이드)로 그려진다.

- `orr_gfx::Light::shadow_cascades`(1~4, 기본 4)가 단계 수다. 해의 `shadow_range`가 0보다 클 때, 즉 그림자 영역이 시점을 따라갈 때만 2 이상이 쓰인다.
- 단계가 둘 이상이면 각 단계가 시점 방향으로 점점 먼 구간을 맡는다. 전체 거리는 눈에서 `shadow_range`의 1.5배까지다. 가까운 단계일수록 구간이 짧아 그림자가 선명하다. 각 단계는 맵의 4분의 1 칸(1024²)에 그려진다. 단계 하나는 예전처럼 맵 전체를 쓴다.
- 구간 경계는 기하 분할 3, 균등 분할 1의 비율로 섞어 정한다. 다음 단계는 앞 단계의 끝 12%부터 덮는다. 각 단계는 자기 구간을 감싸는 구를 덮고, 구의 반지름을 1미터 단위로 올리고 중심을 텍셀 단위로 맞춰서 시점이 움직여도 그림자 가장자리가 떨리지 않는다. 단계 끝부분 12%에서 다음 단계로 부드럽게 넘어가고, 마지막 단계는 햇빛으로 넘어간다.
- 그림자를 받는 셰이더는 엔진의 `orr_render::SHADOW_CASCADES_WGSL`에 있는 `cascaded_visibility`를 쓴다. 정적 모델, 스키닝 모델, 도형, 표면 셰이더, 야외 패스(나무, 물), 용 패스가 모두 같은 함수를 쓴다.
- 그림자를 그리는 쪽은 단계마다 조명 행렬을 바꿔 다시 그린다. 렌더러는 단계마다 제출(submit)한 뒤 다음 단계의 행렬을 쓴다. 등록된 렌더 패스의 그림자 단계 `encode`는 단계마다 한 번 불리고, `frame.shadow`에 그 단계의 행렬(`light_vp`)과 칸(`viewport`)이 들어 있다. 패스는 `Command::SetViewport`로 칸을 정하고 그린다.
- RHI에 그림 영역을 정하는 `Command::SetViewport`가 추가되었다.
- 코드에서는 `ImportedSceneRenderer::shadow_cascades`로 정한다. 에디터는 씬의 해 조명에서 이 값을 읽는다.
- Forest Valley의 해는 4단계, `shadow_range` 260이다. 그래서 그림자가 눈에서 약 390미터까지 그려진다.

### 1.18 스포트라이트·점광원 그림자

`orr_gfx::Light`의 `cast_shadows`를 켠 스포트라이트와 점광원은 그림자를 드리운다. 한 프레임에 스포트 최대 4개(`MAX_SPOT_SHADOWS`), 점광원 최대 2개(`MAX_POINT_SHADOWS`)이고, 그 뒤의 것은 그림자 없이 비춘다.

- 스포트 그림자 맵은 해 그림자 맵과 따로 있고(2048²), 스포트와 점광원이 칸을 나눠 쓴다. 스포트는 1칸, 점광원은 큐브의 6면마다 1칸이다(최대 16칸, `MAX_SHADOW_TILES`). 칸이 4개 이하면 2×2 격자(1024² 칸), 넘으면 4×4 격자(512² 칸)다. 맵 크기는 같아서 점광원을 켜도 메모리가 늘지 않고, 대신 칸 해상도가 반으로 준다. 그림자 드리우는 빛이 없는 프레임에는 1×1로 두어 메모리를 쓰지 않는다.
- 점광원의 면은 +x, -x, +y, -y, +z, -z 순서이고 각각 시야각 90°에 조금 더한 정사각 원근 행렬로 그린다. 받는 쪽은 빛에서 점으로 가는 방향의 가장 큰 축으로 면을 고른다. 면 경계에서 3×3 필터가 옆 면으로 넘어가지 않게 시야각을 조금 넓혔다.
- 각 스포트는 바깥 원뿔보다 조금 넓은 정사각 원근 행렬로 그린다. 장면의 정적·인스턴스·절차 도형·스키닝 배치가 그림자를 드리운다. 등록된 렌더 패스(나무 등)는 아직 스포트 그림자를 드리우지 않는다.
- 받는 쪽은 `scene_lights.wgsl`의 `scene_spot_fill`이 점마다 빛별 가시도를 3×3 비교 샘플로 구하고, 스포트와 점광원 빛에 곱한다. 법선 방향 오프셋은 빛에서 멀수록 커진다(가장 넓은 칸의 한 텍셀 크기를 따라감).
- 해 그림자가 꺼져 있어도 그림자 드리우는 스포트나 점광원이 있으면 공유 그림자 경로를 쓴다(해 캐스케이드 0개).
- 칸마다 장면 그림자 드리우는 물체를 한 번씩 다시 그린다. 점광원 하나는 그리기 6번이다.
- 행렬과 칸은 `ShadowCascades` 유니폼 뒤에 붙는다(`spot_vp`, `spot_tiles` 각 16개, `spot_info`). 그래서 이 유니폼 크기는 1712바이트다.

### 1.19 데칼 (`orr_gfx::Decal`, `orr_render::Decal`)

데칼은 상자 안의 불투명 표면에 색을 투영한다. 얼룩, 그을음, 밝은 벽의 페인트 같은 용도다.

- `orr_gfx::Decal`은 엔티티의 `Transform3`(또는 물리 바디)가 상자 중심을 정하고, 엔티티가 바라보는 방향으로 투영한다. roll은 그 방향을 축으로 데칼을 돌린다. 필드는 `color`, `opacity`, `size`(폭·높이·깊이, 깊이는 투영 방향), `softness`(가장자리가 흐려지는 비율), `shape`(round·square), `enabled`다.
- `orr_gfx_view::scene_look`이 켜진 데칼을 `SceneLook::decals`로 읽고, `apply`가 `RenderList3D::decals`에 넣는다. 에디터 뷰포트는 이것을 `ImportedSceneRenderer::decals`로 넘긴다.
- 그리기는 불투명 배치와 `Opaque` 단계의 렌더 패스 다음, `Sky` 단계 전에 하는 전체 화면 패스 하나다(`decals.wgsl`). 픽셀마다 깊이로 월드 위치를 복원하고, 데칼 상자마다 상자 공간 좌표를 구해 안에 들어가는 데칼의 색을 곱한다. 파이프라인은 곱하기 블렌드(`orr_rhi::Blend::Multiply`)로 장면 색에 그 값을 곱한다.
- 곱하기라서 조명과 그림자는 데칼 아래에서도 그대로다. 확산광에서는 알베도에 곱한 것과 같다. 대신 표면을 더 밝게 할 수는 없다(어두운 바닥에 흰 페인트는 안 된다).
- 투영 방향에서 약 70° 넘게 돌아간 표면은 흐려져 사라진다. 그래서 바닥 데칼이 옆 벽에 줄무늬로 늘어나지 않는다. 표면 방향은 이웃 픽셀의 깊이로 구한다. 상자 깊이의 양 끝 10%에서도 흐려진다.
- 렌더러에 아틀라스 하나를 둘 수 있다(`ImportedSceneRenderer::set_decal_atlas`, RGBA8 sRGB, 최대 4096²). `orr_render::Decal::region`이 아틀라스의 사각형을 고르면 그 색에 데칼 색을 곱하고, 알파가 덮는 정도가 된다. 선형 필터가 옆 영역을 읽지 않게 샘플 위치를 영역 안쪽 반 텍셀로 제한한다. `orr_gfx::Decal`은 아직 아틀라스 영역을 고르지 못한다.
- 한 프레임에 최대 32개(`MAX_DECALS`)이고 그 뒤의 것은 그리지 않는다. 크기가 0 이하이거나, 불투명도가 0이거나, 값이 유한하지 않은 데칼은 건너뛴다.

### 1.20 절두체·오클루전 컬링 (`orr_render::visibility`)

`ImportedSceneRenderer::culling`(`Culling { frustum, occlusion }`, 둘 다 기본으로 켜짐)이 절차 도형(구, 상자, 캡슐, 평면)의 메인 패스에서 보이지 않는 인스턴스를 뺀다.

- 절두체: 인스턴스의 경계구가 카메라 시야의 여섯 평면 밖이면 뺀다.
- 오클루전: 화면에서 큰 상자와 평면(반지름 / 거리가 0.05 이상인 것, 큰 순서로 최대 64개)을 CPU의 128×72 깊이 버퍼에 그린다. 면마다 가장 먼 꼭짓점의 깊이로, 그 면이 완전히 덮는 칸에만 쓴다. 면을 삼각형 둘로 나누지 않고 사각형 그대로 그려서 대각선을 따라 빈 틈이 생기지 않는다. 경계구가 걸치는 모든 칸에 경계구의 가장 가까운 점보다 가까운 가림막이 있으면 가려진 것으로 본다. 눈 쪽을 향한 면만 그린다. 메인 패스가 뒷면을 그리지 않으므로, 뒤에서 본 평면과 안에서 본 상자의 벽은 가리지 못한다. 카메라 앞 평면에 걸치는 가림막과 인스턴스는 쓰지 않는다.
- 두 판단 모두 그리는 쪽으로 기울어 있어서, 보이는 것을 빼는 일은 없고 가려진 것 중 일부를 놓친다. 테스트는 컬링을 켜고 끈 그림이 픽셀 단위로 같은지 확인한다.
- 종류마다 보이는 인스턴스를 앞에(목록 순서 유지), 빠진 것을 뒤에 두어 한 버퍼에 올린다. 메인 패스는 앞부분만 그리고 그림자 패스는 전부 그린다. 그래서 화면 밖이나 벽 뒤의 물체도 그림자를 계속 드리운다.
- `FrameStats::culled_instances`가 메인 패스에서 뺀 수다.
- 표면 셰이더를 쓰는 절차 도형도 같은 경계구로 컬링한다. 표면 셰이더는 정점을 옮기지 못하므로 내장 재질과 경계가 같다. 셰이더·이미지·종류가 같은 묶음 안에서 보이는 인스턴스를 앞에 두고, 메인 패스는 그 앞부분만 그린다. 그림자 패스는 묶음 전체를 그린다. 표면 셰이더 도형은 가림막이 되지 않는다. 뺀 수는 `FrameStats::culled_instances`에 더해진다.
- 인스턴스 없이 그리는 정적 모델(`ImportedBatch::Static`)은 한 덩어리로 합쳐 그리지 않고 프리미티브마다 드로가 있다. 그래서 드로마다 컬링한다. 경계는 프리미티브의 로컬 AABB를 노드 변환으로 옮긴 월드 상자이고, 모델을 올릴 때 한 번 구한다. 그림자 패스는 전부 그린다. 뺀 수는 `culled_model_draws()`에 들어간다.
- 인스턴스 정적 모델(`ImportedBatch::StaticInstances`)과 스키닝 모델(`ImportedBatch::Skinned`)도 같은 설정으로 컬링한다. 정적 모델은 드로(인스턴스 × 프리미티브)마다 로컬 AABB 여덟 꼭짓점을 월드로 옮긴 상자를, 스키닝 모델은 인스턴스마다 현재 포즈로 변형한 정점의 월드 상자(`SkinnedBounds`)를 쓴다. 가림막은 그 프레임 모든 절차 배치의 상자와 평면이다. 메인 패스만 건너뛰고 그림자 패스는 전부 그린다. `ImportedSceneRenderer::culled_model_draws()`가 직전 프레임에 뺀 모델 드로 수다.
- CPU 비용(`cargo run --release -p orr_render --example culling_cost`, 벽 8개 뒤의 공 격자, 이 개발 PC 기준):

| 공 | 절두체만 | 절두체+오클루전 | 그리는 공(절두체만 → 둘 다) |
|---|---|---|---|
| 1,000 | 0.013 ms | 0.13 ms | 907 → 186 |
| 10,000 | 0.10 ms | 0.89 ms | 9,095 → 1,812 |
| 50,000 | 1.1 ms | 4.6 ms | 45,579 → 9,081 |

### 1.21 에디터 씬과 장면 창 (`orr_editor::scenery_scene`)

**문제.** `Edit > Forest Valley scene…` 창은 `orr_scenery::Renderer`로 생성된 계곡을 따로 그린다. 창의 설정 36개는 그 계곡에만 적용되었고, 에디터 뷰포트의 씬에는 닿지 않았다.

**두 렌더러의 차이.**

| | 뷰포트 (`orr_render` 합성 렌더러) | 장면 창 (`orr_scenery::Renderer`) |
|---|---|---|
| 입력 | 씬 컴포넌트: `Light`, `Sky`, `Environment`, `PostProcess`, `Terrain`, `Water`, `Scatter`, `Camera`, `Material`, `ViewRef` | 생성된 `World` 하나와 `Settings` |
| 하늘·물·식생 | `orr_scenery::passes::OutdoorPass`(같은 셰이더)를 렌더 패스로 붙여 그린다 | 같은 셰이더를 직접 그린다 |
| 모델·표면 셰이더·선택·기즈모·Play | 있다 | 없다 |
| 설정 | 컴포넌트 필드 | `Settings` 구조체 |

뷰포트는 이미 `orr_scenery`의 하늘·물·식생 코드를 쓴다. 그래서 뷰포트 전체를 `orr_scenery::Renderer`로 바꾸는 (a)안은 모델, 표면 셰이더, 선택, 기즈모, Play를 버리거나 다시 만들어야 한다. 작은 변경이 아니다.

**결정: (b) 창의 설정을 열린 씬의 컴포넌트에 적용한다.** 창에 `Open scene` 모드를 둔다. 컨트롤을 바꾸면 그 컨트롤에 해당하는 컴포넌트 필드가 일반 씬 편집(실행 취소, 저장, 인스펙터)으로 바뀐다. 창은 모드를 바꿀 때 씬의 값을 읽어 컨트롤에 보여 준다. 구현은 `crates/orr_editor/src/scenery_scene.rs`다.

이유는 세 가지다. 첫째, 뷰포트의 선택·기즈모·ViewRef 모델·Play가 그대로 남는다. 둘째, 값이 씬 파일에 저장되어 내보낸 게임에도 따라간다. 셋째, `orr` 명령과 에이전트도 같은 필드를 고친다.

**컨트롤과 필드.**

| 컨트롤 | 씬 필드 |
|---|---|
| Sun: Hour | 해(첫 번째 켜진 방향광)의 `Transform3.rotation` |
| Sun: Intensity, Shadows: Wide range, Sun shadows | 해의 `Light.intensity`, `shadow_range`, `cast_shadows` |
| Sun: Ambient | `Environment.ambient` |
| Sky 4개, Fog 3개, Wind 2개 | `Sky`의 같은 이름 필드. Fog density는 0.7배(생성된 씬의 값) |
| Water: Clarity, Ripples, Sun glint, Deep water color | 모든 `Water`의 같은 이름 필드 |
| Water: Flow speed | 모든 `Water.flow`의 크기. 방향은 그대로 |
| Look: Exposure | `PostProcess.exposure` |
| Look: Auto exposure, Adaptation speed, Bloom, Bloom threshold, Light shafts, Saturation, Contrast, Vignette, Grain | `PostProcess.effects`의 `auto_exposure`, `bloom`, `light_shafts`, `color_grade`, `vignette`, `film_grain`. 없는 효과는 빈 칸에 넣는다. Grain은 0.04배 |

창의 컨트롤 36개는 모두 씬 필드에 대응한다. 새로 생긴 필드는 다음과 같다. 기본값은 이전에 뷰포트가 쓰던 고정값과 같아서 기존 씬은 같은 모습으로 보인다.

| 컨트롤 | 씬 필드 (기본값) |
|---|---|
| Shadows: Softness | 해 `Light.shadow_softness`(1). 그림자 필터 간격(텍셀)이다. 공유 그림자 경로(`ImportedSceneRenderer::shadow_softness`)에 들어가므로 해 그림자를 받는 모든 셰이더에 적용된다 |
| Shadows: Sharp range | 해 `Light.shadow_sharp_range`(0). 가장 가까운 캐스케이드가 끝나는 거리(미터)다. 0은 엔진의 기본 분할이고 이때 컨트롤은 값을 바꾸지 않는다. 나머지 캐스케이드가 남은 구간을 나눈다 |
| Water: Foam | 모든 `Water.foam`(1) |
| Ground: Caustics | 모든 `Water.caustics`(0). 얕은 물 아래 바닥의 빛 무늬다. 에디터의 지형 셰이더는 물의 위치를 몰라서 물 패스가 그린다. 0이면 그리지 않는다 |
| Vegetation: Translucency, Leaf detail, Autumn trees, Grass distance, Tree detail distance, Leaf tint | 모든 `Scatter`의 `translucency`(1), `leaf_detail`(1), `autumn`(0.14), `grass_distance`(85), `detail_distance`(1), `tint`(1,1,1). 패스는 스캐터마다 따로 uniform을 쓰므로 스캐터마다 값이 다를 수 있다. 컨트롤은 첫 스캐터(Autumn은 활엽수, Grass distance는 풀)의 값을 보여 준다 |
| Ground: Bumps | 지형 `Material`의 표면 셰이더 숫자 `bumps`(`values[i]`와 `overrides` 비트). 셰이더 파일을 읽어 위치를 찾는다 |

필드가 늘어서 프레임 배치가 바뀌었다. 이를 쓰는 게임의 체크섬은 의도적으로 바뀌었다: `golden_yard60` 0xa7da82e23e15b9ff → 0x47723039e9bdb0b4, `golden_yard150` 0x14d3d27b2c87519b → 0x9abbd0415c21b868, `orr_wasm_bench`의 `physics3d_1000_tick` 0x03ff3e4d279a3d61 → 0x3a512264fc1f80f0. 씬 파일은 새 필드를 모두 적어야 읽힌다. 아래 TerrainYard3D의 빈 시뮬 체크섬도 다시 바뀌었다.

**적용 범위.** 컴포넌트를 등록한 게임(Yard3D, ViewYard3D, TerrainYard3D, NavigationYard3D, Room)의 씬에 적용된다. 메시 게임(`MeshNavigation`, `MeshHazardsV1`)은 아직 `orr_gfx`를 등록하지 않아 이 모드가 꺼져 있다. 이유는 이 절 끝의 "메시 게임이 남은 이유" 항목에 있다. 같은 이유로 1.14의 첫 항목이 남아 있다. 터레인 문서(`TerrainYard3D`)는 `orr_gfx::register`와 `init`을 넣어 `Light`, `Sky`, `Environment`, `PostProcess`, `Water`를 가진다. 입장 검사(`validate_scene_frame`)는 `Body`와 `Collider`만 보므로 바뀌지 않았다. 뷰포트는 문서의 프레임에서 `YardFrame`을 뽑는 같은 경로를 쓰므로 그림 코드도 그대로다. 터레인 문서는 지형을 여전히 `orr_gfx::Terrain`이 아니라 터레인 세션의 모델로 그린다. 기본 하늘은 꺼져 있고 기본 환경·후처리 값이 이전의 고정 조명과 같으므로, 해(`sun` 방향광)가 없는 이전 문서도 같은 모습으로 열린다. 다만 해가 없으면 Hour가 아무것도 바꾸지 못한다. 체크인된 `scenes/terrain_sphere.scene.yaml`에는 이전 조명과 같은 값의 해가 들어 있다. 이 게임의 상태에 싱글턴 세 개가 늘었으므로 TerrainYard3D의 프레임 체크섬은 전과 다르다. 빈 시뮬(`Simulation::<TerrainYard3D>::new((), 60, 42)`)의 `0x5ed3bc1521e4953e`가 `0x7b028584fdb00177`이 되었다. 이 게임에는 고정된 골든 값이 없고, 다른 게임의 골든(`orr_games --test golden`)은 그대로다.

**내비게이션 문서(`NavigationYard3D`).** 같은 방식으로 `orr_gfx::register`, `register_reflect`, `init`을 넣었다. 이 게임의 입장 검사는 엔티티를 하나도 허용하지 않았다(`scene.entities`는 비어야 하고 살아 있는 엔티티는 파생 에이전트 하나여야 했다). 이제 저작된 엔티티는 `orr_gfx::Transform3`을 가진 렌더 엔티티(해와 다른 조명)만 허용한다. `Body`, `Collider`, `RuntimeAgent`는 여전히 저작할 수 없고, 입장 뒤 프레임은 파생 에이전트 하나와 렌더 엔티티만 가질 수 있다(`orr_games::navigation_yard3d_game::is_render_only_authoring`, `validate_scene_frame`, 순찰 입장 검사의 영 핀 경로). 뷰 스트림 스키마(`yard3d_view_schema`)는 위치 자세만 싣고 `orr_gfx` 컴포넌트를 싣지 않으므로 바뀌지 않는다. 뷰포트는 내비게이션도 `YardFrame::extract`를 쓰므로 그림 코드는 그대로이고, 지형과 경로 겹침 모델은 이전처럼 내비게이션 입장 결과에서 온다. 체크인된 `scenes/navigation_point.scene.yaml`에는 이전 조명과 같은 값의 해가 들어 있다. 빈 판인 `navigation_blank.scene.yaml`은 그대로 비어 있다. 해가 없는 이전 파일은 같은 모습으로 열린다(테스트가 두 그림의 평균 색 차이가 4 미만임을 확인한다). 이 게임의 상태에 싱글턴이 늘었으므로 빈 시뮬(`Simulation::<NavigationYard3D>::new((), 60, 42)`)의 프레임 체크섬은 `0x181f3230aec72d20`에서 `0x5b95f2ffe824a594`로 바뀌었다. 이 게임에는 고정된 골든 값이 없다. 테스트는 `crates/orr_editor/tests/scenery_scene_navigation.rs`와 `crates/orr_remote/tests/navigation_yard3d.rs`다.

**Room 문서.** `RoomEscapeV1`이 `orr_gfx::register`, `register_reflect`, `init`과 방 전용 컴포넌트 `RoomEscapeV1::LightRule`(점광원이 플레이어를 따라가는지, 언제 켜지는지)을 등록한다. 조명 문서(`room.lighting.json`), 조명 창, 환경 프리셋 파일, `room-lighting` 기능, `orr_new_lit_room`은 없앴고 매니페스트의 `lighting` 필드는 거절한다. 입장 검사(`validate_initial_frame`)와 저작 전 검사(`room_project::validate_document`)는 방 배우(`Actor`, `Body`, `Collider`)와, `Transform3`와 `Light`(점광원은 선택적으로 `LightRule`)만 가진 조명 엔티티를 받는다. 조명은 방향광 하나와 점광 하나까지이고, 환경과 노출 값의 범위를 검사한다. 그 밖의 `orr_gfx` 컴포넌트, 배우에 붙은 렌더 컴포넌트, 역할 없는 엔티티는 전과 같이 거절한다. 플레이어, 캡처, 내보내기는 `RoomRenderer`가 그리는 프레임에서 `orr_gfx_view::scene_look`으로 해, 환경, 노출, 톤 매핑을, 첫 켜진 점 `Light`와 `LightRule`로 점광원(`PointLightSettings`)을 읽는다(`room_view::lighting_for_frame`, `point_light_settings`). 방은 해의 그림자 설정과 상관없이 그림자 없이 그린다. 에디터 뷰포트는 일반 씬 경로로 같은 프레임의 `look`을 쓴다. 필드 대응표는 [room-lighting.md](room-lighting.md)에 있다. 이 게임의 상태에 컴포넌트 아홉 개와 싱글턴 세 개와 방 전용 컴포넌트 하나가 늘었으므로 Room의 프레임 체크섬은 전과 다르다. 새 프로젝트 템플릿의 초기 체크섬은 `0x0d36cae60075d641`에서 `0xc6b08f4b43d8b9c9`가 되었다. 고정된 Room 골든 값은 없고, 다른 게임의 골든(`orr_games --test golden`)은 그대로다. 변환한 Room의 1024x768 캡처는 조명이 없는 기본 방이 픽셀까지 같고(차이 0), 해·환경·점광원이 있는 방은 픽셀 15개가 채널 값 1만큼 다르다(고정소수점 반올림). 테스트는 `crates/orr_games/src/room_escape_game.rs`, `crates/orr_sample/tests/room_scene_lighting.rs`, `room_scene_lighting_gpu.rs`, `crates/orr_editor/tests/scenery_scene_room.rs`다. 한계: 플레이어와 캡처는 하늘, 안개, 블룸 같은 효과를 그리지 않는다. 씬에는 저장되고 장면 창에서 고칠 수 있다.

**메시 게임이 남은 이유.** `MeshNavigation`과 `MeshHazardsV1`은 조명과 후처리를 씬 컴포넌트가 아니라 씬 옆의 메시 조명 프로필(`mesh_lighting_panel`)이 모두 정한다. 컴포넌트만 등록하면 창의 컨트롤이 씬 값을 고쳐도 프로필이 있는 씬에서는 뷰포트가 바뀌지 않는다. 내보낸 플레이어도 프로필을 따른다. 그 밖에 뷰포트가 프레임에서 `YardFrame`을 뽑지 않아 `look`이 없고, 후처리는 `mesh_post_process_runtime`이 정한다. Room처럼 프로필 값을 컴포넌트로 옮기고 뷰포트와 플레이어가 컴포넌트에서 읽게 하는 것이 다음 일이다.

**편집 방식과 한계.**
- 슬라이더를 끄는 동안은 하나의 실행 취소 항목이다. 한 번에 바뀌는 서로 다른 필드가 64개를 넘으면 에디터가 끌기를 취소한다. `Water` 컨트롤은 모든 물 엔티티의 같은 필드를 쓰므로 `world.patch_many` 요청 하나(끌기에서는 필드 하나)로 보낸다. 그래서 물이 몇 개든 실행 취소 항목은 하나이고 끌기가 취소되지 않는다. 요청 하나는 엔티티 4096개까지 받는다. Forest Valley는 18개이고, 테스트는 118개로 확인한다.
- 씬의 해는 첫 번째 켜진 방향광이다. 해가 물리 몸체(`Body`)로 놓인 씬에서는 Hour가 회전을 바꾸지 못한다.
- Hour는 해의 방향 가운데 방위각만 시각으로 되돌린다. 씬의 해가 창의 해 경로와 다른 고도에 있어도 시각을 한 번 바꾸면 창의 경로를 따른다.
- 창은 씬 값을 모드를 바꿀 때와 `Read scene values`를 누를 때 읽는다. 인스펙터나 실행 취소로 바뀐 값은 그때까지 컨트롤에 반영되지 않는다.
- 뷰포트 그림은 바뀌지 않았다. 같은 `orr_render` 경로이므로 프레임 시간도 같다. 에디터 테스트(`crates/orr_editor/tests/scenery_scene.rs`)에서 RTX 4060으로 Forest Valley를 재면 창이 닫혔을 때 4.8 ms, 창이 씬을 고치는 모드로 열려 있을 때 5.4 ms였다(동기화와 두 단계 실행 포함, 평균).

### 1.14 지금의 한계

- Yard3D, ViewYard3D, 지형 문서, 내비게이션 문서, Room이 `orr_gfx`를 등록했다. 메시 게임은 아직 메시 조명 프로필이라는 별도 파일을 쓴다. Room의 플레이어와 캡처는 해, 환경, 노출, 톤 매핑, 점광원만 그린다.
- 조명 프로브 굽기(`Bake`)는 씬 조명을 읽지 않고 게임 기본 조명으로 굽는다.
- 웹, 안드로이드, FFI 클라이언트와 데스크톱 실행 파일은 이 컴포넌트들을 그리지 않는다. 에디터만 그린다.
- 에디터 뷰포트에서 조명 표지를 클릭해 선택할 수는 없다. 계층 창에서 선택한다.
- 표면 셰이더는 절차 도형, 정적 모델, 스키닝 모델, 지형에 적용된다. 모델은 합성 렌더러(`ImportedSceneRenderer`)로 그릴 때만 적용된다.
- 셰이더 오류는 에디터에만 보인다. `orr` 명령의 응답에는 나오지 않는다.
- 셰이더 검사기(naga)가 `orr_render`의 필수 의존성이어서 웹 빌드 크기가 늘어난다.
- 빛줄기는 원근 카메라에서만 그려진다. 높이 안개도 원근 카메라를 기준으로 계산한다. 높이 안개와 자동 노출은 HDR 후처리가 켜져 있을 때만 적용된다.
- 같은 종류의 효과를 목록에 두 번 넣으면 첫 번째만 쓴다.
- 움직임 벡터는 절차 도형, 정적 모델 인스턴스, 스키닝 모델에만 있다. 표면 셰이더를 쓰는 인스턴스, 디버그 선, 단독 `Static` 배치, 렌더 패스(지형, 식생, 수면 등), 입자는 카메라 움직임만 재투영한다. 이들이 스스로 움직이면 이웃 범위 제한에 의존하고, 빠르게 움직일 때 경계가 FSR 2보다 덜 선명하다.
- 스키닝 모델의 모프 타깃 가중치가 프레임 사이에 바뀐 움직임은 벡터에 들어가지 않는다(이전 프레임에도 현재 모프된 정점을 쓴다). 표면 셰이더가 정점을 옮기는 경우도 마찬가지다.
- 움직임 벡터는 인스턴스 순서로 이전 프레임과 짝짓는다. 한 배치에서 인스턴스를 앞에서 지우거나 끼워 넣어 수가 같게 유지하면 짝이 어긋나 그 프레임의 벡터가 틀린다. 인스턴스 수가 바뀌는 프레임은 안전하게 처리된다.
- 움직임 벡터 패스는 불투명 지오메트리를 한 번 더 그리므로, `taa`나 `motion_blur`를 켜면 정점 비용이 늘고 장면 크기의 `Rgba16Float` 텍스처가 하나 더 생긴다(후처리 메모리 한도에 포함). 투명한 입자는 깊이 기준으로 재투영된다.
- 툰 셰이딩은 화면 후처리다. 재질마다 단계 수를 다르게 하려면 표면 셰이더에서 직접 계산한다.
- 사용자 후처리 패스(`post` 단계)는 아직 없다. 효과는 엔진의 목록에서만 고른다.
- 렌더 패스는 `ImportedSceneRenderer`에만 등록된다. 절차 도형만 그리는 `Renderer3D` 단독 경로에는 없다.
- 컬링은 절차 도형(내장 재질과 표면 셰이더)과 정적·스키닝 모델(인스턴스 여부와 무관)을 다룬다. 선과 등록된 렌더 패스는 컬링하지 않는다. 가림막은 내장 재질의 상자와 평면뿐이고 표면 셰이더 도형과 모델은 가리지 못한다.
- 컬링된 인스턴스도 움직임 벡터에서는 목록 순서로 이전 프레임과 짝을 짓는다. 메인 패스에 올리는 순서만 바뀌므로, 컬링이 켜졌다 꺼져도 가짜 움직임은 생기지 않는다. 표면 셰이더 도형과 단독 `Static` 배치는 움직임 벡터가 없고 카메라 움직임만 재투영한다. 오클루전은 인스턴스마다 약 90 ns가 들어서, 가림막이 없는 넓은 장면에 인스턴스가 아주 많으면 `culling.occlusion`을 끄는 편이 낫다. `Renderer3D` 단독 경로에는 컬링이 없다.
- 데칼은 곱하기라 어둡게 하거나 물들이기만 한다. 노멀 맵, 거칠기, 발광을 바꾸지 않는다. 투명 물체와 입자, 하늘에는 그려지지 않는다. 움직이는 물체 위에서는 상자에 고정되어 미끄러진다. `Renderer3D` 단독 경로에는 없다. 픽셀마다 모든 데칼을 검사하므로 비용은 화면 크기 × 데칼 수에 비례한다.
- 스포트·점광원 그림자는 등록된 렌더 패스의 물체를 넣지 않는다. 점광원 그림자는 빛의 범위 밖 물체를 미리 걸러내지 않고 6면 모두 그린다.
- 캐스케이드는 단계마다 그림자 그리기를 따로 제출한다. 단계 수만큼 그리는 호출이 늘어난다. `Renderer3D` 단독 경로(합성 렌더러 밖)는 캐스케이드 없이 자기 그림자 맵 하나를 쓴다.
- `Scatter`는 지형 높이와 경사, 물만 본다. 원래 Forest Valley의 숲 밀도 지도(빈터, 강가 비우기)는 아직 없다.
- 용의 지면 충돌은 32×32 격자의 근삿값이다. 나무와는 부딪히지 않는다. 용의 몸통은 표면 셰이더가 아니라 패스 자체 셰이더로 그린다.
- 씬 파일 형식은 모든 필드를 요구한다. `Light::shadow_range`, `Light::shadow_cascades`, `Material::texture_0`~`texture_3`이 추가되고 `PostProcess`가 효과 목록으로 바뀌었다. 그래서 전에 저장한 씬의 `orr_gfx::Light`, `orr_gfx::Material`, `orr_gfx::PostProcess`는 새 형식으로 고쳐야 열린다.

## 2. 아직 안 되는 것과 설계

아래는 결정한 방향이다. 구현 순서는 4절에 있다.

### 2.1 터레인 컴포넌트

지금은 지형이 두 갈래다. 충돌용 높이 데이터는 `TerrainScenePin` 싱글턴이 `.orrt` 파일을 가리킨다. 외형은 `<지형>.surface.json` 별도 파일의 PNG 한 장이다. 씬에서 지형을 고르거나 외형을 바꿀 수 없다.

설계:

- `orr_gfx::Terrain` 컴포넌트를 엔티티에 붙인다. 필드는 지형 에셋 참조, 레이어 최대 4개(각 레이어의 색 또는 텍스처 참조, 타일 크기, 높이·경사 범위), `RenderLayers`, 그림자 받기와 드리우기다.
- 높이 데이터는 지금처럼 에셋으로 남는다. 시뮬에는 복사하지 않는다(설계 v1 §3.3).
- 선행 과제: 리플렉션에 `AssetRef` 형식이 없다. 지금은 `[u8; 256]` 바이트 배열로 경로를 넣는다. `orr_reflect`에 에셋 참조 종류와 인스펙터의 에셋 선택 위젯을 먼저 추가한다(`docs/asset-pipeline-v1.md`의 후속 설계 항목).
- 지형 전용 셰이더(레이어 혼합, 경사 기반 바위)를 만든다. `orr_scenery`의 `terrain.wgsl`이 출발점이다.

### 2.2 머티리얼과 셰이더 규약 (1.6에 일부 구현)

지금은 셰이더가 엔진 안에 고정되어 있다. 게임은 자기 셰이더를 넣을 수 없다. 기존 셰이더 조합은 주석 표지를 문자열로 바꾸는 방식이다.

설계:

- 셰이더 언어는 WGSL로 유지한다(설계 v1 §0 2번).
- 엔진이 **표면 함수 규약**을 정한다. 사용자 셰이더는 다음 함수 하나만 쓴다.

```wgsl
// 엔진이 준비하는 입력
struct SurfaceInput { world: vec3<f32>, normal: vec3<f32>, uv: vec2<f32>, color: vec4<f32>, time: f32 };
// 사용자가 돌려주는 값
struct Surface { albedo: vec3<f32>, normal: vec3<f32>, roughness: f32, metallic: f32, emissive: vec3<f32>, alpha: f32 };
fn surface(in: SurfaceInput) -> Surface;
```

- 조명, 그림자, 안개, 레이어, 출력 인코딩은 엔진 셰이더가 맡는다. 사용자는 표면만 정하므로 렌더 경로가 바뀌어도 사용자 셰이더는 그대로 동작한다.
- `orr_gfx::Material` 컴포넌트가 셰이더 에셋과 매개변수(숫자·색 최대 16개, 텍스처 최대 4개)를 가진다. 인스펙터는 셰이더가 선언한 매개변수 목록으로 위젯을 그린다.
- 조합 방식은 문자열 치환을 그만두고 모듈 단위 결합으로 바꾼다. 후보는 설계 v1이 지목한 naga_oil이다. 도입 전에 wgpu 30과의 호환을 확인한다.
- 셰이더 컴파일 오류는 에디터 콘솔과 `orr` 응답에 파일·줄 번호로 보고한다. 오류가 난 머티리얼은 분홍색 대체 머티리얼로 그린다.

### 2.3 렌더 파이프라인 확장

지금 `ImportedSceneRenderer`는 그림자 → 배치별 색 패스 → 입자 → 후처리 순서가 고정이다. 배치 종류도 닫힌 열거형이다.

설계:

- 한 프레임을 **이름 있는 단계** 목록으로 정의한다: `shadow`, `opaque`, `sky`, `transparent`, `post`, `overlay`.
- 게임과 플러그인은 `RenderPass` 트레이트를 구현해 단계에 등록한다. 엔진은 각 패스에 카메라·조명 유니폼, 깊이 버퍼, HDR 대상, 그림자 맵을 정해진 바인드 그룹으로 넘긴다.
- 등록은 실행 시점이 아니라 게임 초기화 때 한 번 한다. 프레임마다 패스 목록이 바뀌지 않으므로 검증과 예산 계산을 미리 할 수 있다.
- 기존 `ImportedBatch`의 네 종류는 기본 패스로 옮긴다. 외부 동작은 바꾸지 않는다.

### 2.4 후처리 스택

지금 후처리는 bloom 하나와 노출·톤 매핑이다. `orr_scenery`에는 자동 노출, 빛줄기, 색 보정, 비네트, 입자 노이즈가 있지만 엔진 경로에 연결되지 않았다.

설계:

- `orr_gfx::PostProcess`를 **효과 목록**으로 넓힌다. 각 항목은 효과 종류, 켜기, 매개변수다. 순서는 목록 순서다.
- 기본 효과: 자동 노출, bloom, 빛줄기, 색 보정(채도·대비·색온도), 비네트, 필름 입자. `orr_scenery/src/shaders/post.wgsl`의 구현을 옮긴다.
- 사용자 효과는 2.3의 `post` 단계 패스로 등록한다. 입력은 HDR 장면 텍스처와 깊이, 출력은 같은 형식의 텍스처다.
- 노출과 톤 매핑은 항상 마지막 한 번만 한다. 이중 감마와 이중 톤 매핑을 구조로 막는다.

### 2.5 렌더 레이어의 다음 단계

- 카메라 컴포넌트(`orr_gfx::Camera`)에 보이는 레이어 마스크를 둔다. 미니맵이나 UI 전용 카메라를 만들 수 있다.
- 그림자 맵에 그릴 레이어 마스크를 조명에 추가한다.
- 가져온 모델(glTF)에도 레이어를 적용한다. 지금은 기본 레이어로 고정이다.

## 3. `orr_scenery`의 위치

`orr_scenery`(Forest Valley)는 하나의 장면을 위한 독립 렌더러다. 엔진의 씬 컴포넌트와 연결되어 있지 않다. 그 안의 하늘, 안개, 물, 식생, 지형 혼합, 후처리 셰이더는 2.1~2.4를 구현할 때 옮겨 쓸 재료다. 옮기고 나면 Forest Valley를 엔진 컴포넌트만으로 만든 씬으로 다시 만든다. 그것이 렌더링 기능이 엔진에 제대로 들어왔는지 확인하는 기준이다.

## 4. 구현 순서

1. 조명·렌더 레이어·환경광·후처리 기본값 컴포넌트, 에디터 `+ Light`, 조명 표지 (완료)
2. 리플렉션의 에셋 참조 종류와 인스펙터 에셋 선택 위젯 (완료, 1.7)
3. 터레인 컴포넌트와 레이어 혼합 지형 셰이더 (완료, 1.10. 레이어는 표면 셰이더가 맡는다)
4. 머티리얼 컴포넌트와 표면 함수 셰이더 규약, 셰이더 오류 보고, 텍스처, 스키닝 모델 (완료, 1.6과 1.16)
5. 렌더 단계와 `RenderPass` 등록 (완료, 1.11. `post` 단계는 남음)
6. 후처리 효과 목록과 `orr_scenery` 효과 이전 (완료, 1.9)
7. 카메라 컴포넌트와 레이어 마스크 (완료, 1.8)
8. Forest Valley를 엔진 컴포넌트만으로 다시 만들기 (완료, 1.13)
