# sangok-rust: Python ↔ Rust 기능 대조 작업 목록

기준
- Python: sangok-carrot 후보 `trial-merge-1208` @7e764aa71 (ajouatom/carrot-wip 12-14 da550a805 + sangok 수정)
- Rust: bin9208/carrot-rust-dev @8d5cfe332 + 이 브랜치 sangok 커밋
- 차량·젯슨 접속 없이 오프라인으로만 검증. 차 적용은 주인님 별도 허락.

## 1. 프로세스 단위

Python manager 프로세스 63개 전부 `manager-catalog` availability에 Rust 대응 바이너리 있음
(sangok 2개 포함: `h2_station_alert`→sangok-h2, `carrot_auto_upload`→sangok-upload).

## 2. sangok 수정 (완료)

| 항목 | Rust 위치 | 커밋 |
|---|---|---|
| 수소 % (BO_1297) | card legacy powertrain | 607415ba2 |
| 60 km/h 미만 차로 속도 감속 판단 생략 | plannerd lane_model_speed.rs | 9064ba406 |
| HUD 수소 패널 전달·테슬라 테마 | jetlink hud/snapshot.rs, carrot_settings.json | d2b23df14 |
| 수소 충전소 알림 | crates/sangok-h2 | dc927e569 |
| 자동 업로드 | crates/sangok-upload | 2c288a787 |
| 저속 흔들림 | Rust 기존 laneless_curvature_smooth_tau | 해당 없음 |
| 젯슨 워프 단축 | Rust drivingd 컴파일 모델 warped 사용 | 해당 없음 |

## 3. carrot-wip 변경 대조 (Rust 동기화 12-11 오전 이후)

| 순서 | carrot-wip | 내용 | 판정 | 결과 |
|---|---|---|---|---|
| 1 | 6da07a159 | 카메라·방지턱 감속 곡선 설정값 그대로 | Rust 이미 동일 (serv/tick.rs) | 변경 없음 |
| 2 | fc3d9d146 | 실행 중 ATC 차로변경 역조향·분기취소 | 누락 → 이식 | 91b37c369 |
| 3 | 0bf62edd4 | 미리 차로 준비·자동 왼쪽 ATC 제거 | Rust에 원래 없음 | 변경 없음 |
| 4 | a5350e34c (serv) | 경로 감속은 페달 누르는 동안만 | 누락 → 이식 | 9bcfdcb2a |
| 5 | 4f5d82ffa·afc25184a·dfcb8ec00·a5350e34c·fc3d9d146 (route_speed) | 경로 커브 속도 계산 | 기능 있음, 계산 방식 다름(Rust는 NAS 주행 기록으로 조정, 좌회전 8 m 등) | 유지, 실차 비교 필요 |
| 6 | 083ac63f0·94c18aa77 | CPU 코어 재배치(#617), selfdrived core6 | Rust 프로세스 부하 형태가 달라 숫자 이식은 근거 없음 | 차에서 측정 후 결정 |
| 7 | 34c677ef6·c3e50706f | 순정 내비 ADASIS 회전 → ATC | CAN-FD 순정 내비 전용·기본 꺼짐 | 넥쏘 해당 없음 |
| 8 | 3e287f234 (#622) | 순정 경로 매칭(vehicle_navi_route) | Mapbox 타일 기반, Rust에 모듈 없음 | 우리 차 Mapbox 안 씀, 보류 |
| 9 | da550a805 (#627)·9f212fae5·b6bf879e6 (#624) | GV80 PE·카니발 레버·파이썬 float | 다른 차종 / 파이썬 전용 버그 | 해당 없음 |
| 10 | 3efb002e6 | card 명령 시간 기록 | 진단 전용 | 보류 |
| 11 | 1670a1891 | CarrotAssist 안드로이드 앱 백업 | 앱(Java), Rust 아님 | 해당 없음 |

## 4. 남은 차이·검증

- `openpilot-desire` 기존 실패 1개(`sport_and_manual_gears_allow_lane_changes_and_turns`)와 clippy 4건은 원작자 코드에 원래 있던 것.
- 역조향 취소: Rust의 분기 0.5초 유지와 운전자 취소 후 재시도(ATC_CANCELS_MAX)는 그대로 둠. Python은 운전자 역조향에도 재시도 안 함.
- 경로 감속 페달: route 외 커브 감속(vturn·atc)은 Rust의 회전 전 바닥값 하강 그대로.
- 기기 검증(device_validation)·성능 검증은 Rust판 전체가 아직 미실시.

## 5. comma openpilot 1.0 (v1.0 8773a6b3f, 2026-12-16) → sangok-rust

Compared v0.11.2..v1.0 (selfdrive/controls, modeld, monitoring, selfdrived, cereal).

| 1.0 change | Verdict | Commit |
|---|---|---|
| Always-on sleep detection (AlwaysOnSleepFilter, sleepWarning, SLEEP_THRESH 0.5, 15 alerts → lockout until restart) | Ported (monitoring, selfdrived, cereal) | 8a9e26d9d |
| desire_helper: count only steering presses that start after engaging | Ported | 0dc84afb5 |
| ExcessiveActuationCheck: long 1 s buffer, lateral needs steering agreement + valid params | Ported | b7c0e6935 |
| long_mpc model/radar lead fusion (leadsV3.a, pessimistic fallback) | Ported to the carrot MPC lead trajectory | 0f0bedb9d |
| curve_speed.py (-0.5 m/s² for ≥2.8 m/s² planned lateral within 6 s) | Ported to the blended (model) target | 0f0bedb9d |
| modeld curvature floor max(2.5, v) | Already in Rust (modeld/src/action.rs) | - |
| Autospeed always on (ExperimentalMode removed, e2e candidate always) | Not ported: carrot owns ACC/blended mode switching | - |
| accel_boost by personality, T_FOLLOW retune, A_CRUISE/allow_throttle removal | Not ported: carrot has its own accel/following tables | - |
| InitialCruiseSpeedKph | Not ported: carrot cruise init | - |
| New driving models (big/small pkl, supercombo onnx), dmonitoring model | Not ported: carrot model download/compile | - |
| startupCruiseCanceled, warningImmediateUser/System sounds, alert texts, UI | Not ported (UI/sound assets) | - |
| acados qp_solver_iter_max 10 → 20 | Not ported: generated solver | - |
| PandaState fault enum, cereal bridge removal, Chestnut | Not relevant to C3X/NEXO | - |

Cereal ordinals used here differ from upstream (upstream @16/@17 and
event @105/@106 are taken in carrot): sleepWarning @135,
DriverMonitoringState.lockoutUntilRestart @25, sleepAlert1Count @26,
VisionPolicyState.alwaysOnSleep @8. selfdrived/data/alerts.json got the
sleepWarning alert by hand (generator source hashes not refreshed).
Device validation: not run.
