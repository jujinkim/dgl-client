# DGL Vibe 오케스트레이션 기준선

[최종 통합 검증](#최종-통합-검증)에서 최적화 전 원본(`9ea44bf`)과 최종 실행기의 교차 측정값, 독립 안전성 검토, 검사 진입점과 남은 한계를 확인할 수 있다. 모든 벤치마크는 오프라인 모의 CLI와 임시 저장소를 사용하며 실제 유료 모델 지연·토큰 과금·계획 품질을 대체하지 않는다.

## 최종 통합 검증

### 기준선 출처와 비교 범위

- **원본 실행기 (`9ea44bf`, 최적화·계측 전)**: 커밋 `9ea44bf6290a04f5d90dd4ed8685336eea769a7d` (`crates/dgl-vibe` tree `5257e235ef560cfa54f8838f924b0d38e4a9fc8d`, `Cargo.lock` blob `6ccc7262ee5a0db9fab4ca844ab3f4fdccd79d61`, `observer.py` blob `f24754a0421779b9ac4598e70412eb9b453fc28d`)에서 별도 빌드한 dev 프로필 실행기다. 계측 테이블이 없으므로 실행기 내부 계측(`workElapsedMs`, `workPeak`, `workOverlapMs`, `planMs`, `reviewMs`, `probeMs`, `startMs`, `waits`)은 원본에서 **미측정**(`—`)으로 둔다.
- **최종 실행기 (현재 폴더, 마지막 안전성 수정 포함)**: 현재 작업 폴더에서 `cargo build --locked -p dgl-vibe`로 빌드한 dev 프로필 실행기다.
- **중간 기록 제외**: 이전 중간 실행기(`439866db…`, `abf8b999…`)와 다른 시점의 비교차 측정값은 본 비교 표에서 제외했다. 절대 시간은 OS·부하 변동이 크므로 같은 회차의 교차 측정값만 비교한다.

| 대상 | 경로 / 출처 | SHA-256 |
|---|---|---|
| 원본 (`9ea44bf`) | `/private/tmp/dgl-vibe-original-9ea44bf/target/debug/dgl-vibe` | `2a8de4051132fbb1e68c81e98677c97ce067a567579deb6171d6f11283a0d75b` (`__TEXT,__text`: `7975de6dee05ba09775af55fecca8373ddbaac9a396e4a71a2513ed56ec09b8a`) |
| 최종 | `target/debug/dgl-vibe` | `53fa5babc11432784f14c79e3a4e98f584228855f8cb05c9b9ac82f4e7c244ac` |
| 비교 도구·모의 CLI | `tests/compare_bench.py`, `tests/benchmark.py`, `tests/mock/{provider.py,git.sh}` | `01672ac7…`, `9c2221d1…`, `fabca008…`, `ac2fa4fa…` |

**측정 환경**: macOS 26.6.2 arm64 (25G83), Git 2.50.1 (Apple Git-155), rustc/cargo 1.98.1, Python 3.9.6. 협업 2단계, 병렬 한도 3, `orchestrate`·`discuss`·`isolate`·`autoApply`·`autoPlan` 켬, `native`·`yolo` 끔. 각 회차마다 새 HOME·DB를 만들고 원본↔최종 실행 순서를 교대했으며 측정 전 각 실행기를 1회 예열했다.

**공통 비교 지표 (양쪽 동일 산출)**: 이벤트 시각 기반 전체 `wall`, 모의 CLI 로그 기반 호출 수(`calls`)·동시 호출(`callPeak`/`workCallPeak`)·위임 호출 경과(`workCallElapsedMs`)·호출 중첩(`workCallOverlapMs`)·세션 기동(`starts`)·재개(`resumes`)·요청 UTF-8 바이트 합(`bytes`), 격리/적용/충돌/순차 수, 생성 파일 내용 검증.

**재현 명령** (저장소 루트, 다른 빌드·검사와 겹치지 않게 순차 실행):

```sh
# 원본 9ea44bf 재빌드 (W는 빈 절대 경로)
mkdir -p "$W/source"
git archive 9ea44bf6290a04f5d90dd4ed8685336eea769a7d -- Cargo.toml Cargo.lock crates desktop | tar -x -C "$W/source"
(cd "$W/source" && CARGO_TARGET_DIR="$W/target" cargo build --locked --offline -p dgl-vibe)
# 텍스트 섹션 해시 대조: 7975de6dee05ba09775af55fecca8373ddbaac9a396e4a71a2513ed56ec09b8a
otool -s __TEXT __text "$W/target/debug/dgl-vibe" | tail -n +2 | shasum -a 256

# 최종 실행기 빌드 및 교차 측정
cargo build --locked -p dgl-vibe
ORIGINAL="$W/target/debug/dgl-vibe"
BIN=target/debug/dgl-vibe
BENCH=crates/dgl-vibe/tests/compare_bench.py

python3 -I "$BENCH" "$BIN" --original "$ORIGINAL" --git --repeat 3
python3 -I "$BENCH" "$BIN" --original "$ORIGINAL" --git --delay 1000 --repeat 3 --cases graph dirty
python3 -I "$BENCH" "$BIN" --original "$ORIGINAL" --repeat 3
python3 -I "$BENCH" "$BIN" --original "$ORIGINAL" --goal 12000 --repeat 1 --cases direct followup discussion
python3 -I "$BENCH" "$BIN" --scaling --repeat 5 --delay 250
python3 -I crates/dgl-vibe/src/jobs/worker/lifecycle.py "$BIN" --repeat 1
python3 scripts/prune_rust_cache.py --apply
```

### 실제 Git 교차 측정 (60ms 지연, 3회 중앙값 ±σ)

각 칸은 `원본 → 최종`이다. 같으면 한 번만 썼고 원본이 미지원하는 신규 사례(`answer`, `blocked`, `agreement`)나 원본에 없는 내부 계측은 `—`로 표시했다.

| 사례 | 전체 wall ms ±σ (변화) | 위임 호출 경과 ms | 최대 작업(최종) / 최대 호출 | CLI/재개/호출 | 요청 B | 격리/적용/충돌/순차 |
|---|---:|---:|---:|---:|---:|---:|
| direct | 2286.4 ±216.0 → 1499.2 ±10.2 (-34.4%) | 0.0 | —→0 / 1 | 4/1/2 | 2620 → 2513 | 0/0/0/0 |
| independent | 2852.0 ±7.2 → 1712.4 ±42.1 (-40.0%) | 72.7 → 76.1 | —→3 / 3 | 7/1/5 | 8231 → 7460 | 0/0/0/0 |
| different | 4071.7 ±13.0 → 2018.8 ±6.0 (-50.4%) | 70.4 → 116.0 | —→2 / 2 | 6/1/4 | 7367 → 6535 | 2/2/0/0 |
| same¹ | 3822.6 ±26.2 → 1996.2 ±629.0 (-47.8%) | 71.5 → 113.8 | —→2 / 2 | 6/1/4 | 7366 → 6516 | 2/1/1/0 |
| graph | 4646.5 ±13.3 → 3422.3 ±29.5 (-26.3%) | 1710.0 → 1366.9 | —→3 / 1 | 9/1/7 | 10161 → 10637 | 1/1/0/4 → 5/5/0/0 |
| dirty | 3287.5 ±27.1 → 2188.6 ±16.1 (-33.4%) | 413.3 → 166.2 | —→2 / 1 | 6/1/4 | 7357 → 6535 | 0/0/0/2 → 2/2/0/0 |
| after-apply | 3774.6 ±22.7 → 2576.8 ±9.0 (-31.7%) | 813.2 → 565.4 | —→1 / 1 | 6/1/4 | 7362 → 6517 | 1/1/0/1 → 2/2/0/0 |
| read-review | 3695.3 ±25.6 → 2219.7 ±46.7 (-39.9%) | 734.5 → 467.2 | —→1 / 1 | 6/1/4 | 7363 → 6606 | 1/1/0/0 |
| followup | 4398.3 ±13.7 → 2770.8 ±11.4 (-37.0%) | 1446.3 → 836.3 | —→1 / 1 | 7/2/5 | 10436 → 8528 | 1/1/0/1 → 2/2/0/0 |
| discussion | 3174.3 ±5.0 → 1849.5 ±17.4 (-41.7%) | 371.4 → 266.1 | —→2 / 2 | 8/1/6 | 7839 → 6687 | 0/0/0/0 |
| failure | 1785.6 ±36.8 → 1260.0 ±5.8 (-29.4%) | 0.0 | —→0 / 1 | 3/0/1 | 2469 → 2362 | 0/0/0/0 |
| fallback | 2283.4 ±10.8 → 1686.2 ±10.6 (-26.2%) | 0.0 | —→0 / 1 | 5/1/3 | 5478 → 5264 | 0/0/0/0 |
| answer | — → 1254.5 ±17.9 | — → 0.0 | —→0 / —→1 | — → 3/0/1 | — → 2362 | — → 0/0/0/0 |
| blocked | — → 1890.3 ±19.4 | — → 105.8 | —→2 / —→2 | — → 6/1/4 | — → 6576 | — → 2/0/0/0 (생략 2) |
| agreement | — → 1679.1 ±27.6 | — → 70.2 | —→2 / —→2 | — → 6/1/4 | — → 5529 | — → 0/0/0/0 (생략 2) |

¹ `same` 최종 3회 측정값은 `1954.4`, `1996.2`, `3064.1`ms로 1회 OS 스케줄링 스파이크 때문에 σ가 629.0ms였다.

최종 실행기 내부 계측(실제 Git, 60ms, 원본 미측정): `graph`는 `workElapsedMs` 1572.5ms, `workOverlapMs` 284.3ms, 대기 누적 `q532 d2029 r1109 s293`; `dirty`는 `workElapsedMs` 371.7ms, `workOverlapMs` 169.1ms, 대기 누적 `q827`; `direct`는 `probeMs` 268.9ms, `startMs` 318.5ms, 대기 누적 `q466`.

### 실제 Git 긴 지연 교차 측정 (`graph`·`dirty`, 1000ms 지연, 3회 중앙값 ±σ)

60ms 지연에서는 Git 스냅샷·워크트리 생성 비용(~100~150ms)이 모의 응답 시간(60ms)보다 길어 `graph`·`dirty`의 작업 단계는 겹치지만(`workPeak` 3·2, `workOverlapMs` 284.3·169.1ms) 모의 CLI 요청 자체는 겹치지 않았다(`workCallPeak` 1). 격리 준비 비용보다 충분히 긴 1000ms 지연 조건에서 같은 교차 측정을 수행하면 병렬 호출 중첩과 단축 효과가 명확히 분리된다.

| 사례 (1000ms) | 전체 wall ms ±σ (변화) | 위임 호출 경과 ms | 호출 중첩 ms | 최대 위임 호출 | 최종 work 경과 / 중첩 ms | 격리/적용/순차 |
|---|---:|---:|---:|---:|---:|---:|
| graph | 12152.6 ±59.2 → 8265.7 ±42.6 (-32.0%) | 7111.3 → 4243.0 | 0.0 → 1010.4 | 1 → 3 | 4492.3 / 1217.5 (`workPeak` 3) | 1/1/4 → 5/5/0 |
| dirty | 7037.6 ±164.0 → 5048.7 ±16.4 (-28.3%) | 2283.5 → 1107.5 | 0.0 → 914.6 | 1 → 2 | 1318.8 / 1164.1 (`workPeak` 2) | 0/0/2 → 2/2/0 |

### 모의 Git 교차 측정 (60ms 지연, 3회 중앙값 ±σ)

모의 Git은 스냅샷 커밋을 만들 수 없어 `graph`·`dirty`·`after-apply`·`followup`이 양쪽 모두 순차 경로로 동작한다. 따라서 모의 Git 차이는 병렬 probe, 매니저 폴링·잠금 축소, 라운드 전환 개선 등 오케스트레이션 공통 경로 단축을 보여 준다.

| 사례 | 전체 wall ms ±σ (변화) | 위임 호출 경과 ms | 최대 호출 | CLI/재개/호출 | 요청 B | 격리/적용/충돌/순차 |
|---|---:|---:|---:|---:|---:|---:|
| direct | 2240.4 ±29.5 → 1448.7 ±16.7 (-35.3%) | 0.0 | 1 | 4/1/2 | 2620 → 2513 | 0/0/0/0 |
| independent | 2833.4 ±9.3 → 1652.8 ±14.9 (-41.7%) | 71.6 → 75.5 | 3 | 7/1/5 | 8231 → 7460 | 0/0/0/0 |
| different | 3356.6 ±15.3 → 1765.4 ±7.2 (-47.4%) | 71.2 → 87.8 | 2 | 6/1/4 | 7367 → 6499 | 2/2/0/0 |
| same | 3360.4 ±92.0 → 1828.6 ±25.3 (-45.6%) | 74.5 → 87.0 | 2 | 6/1/4 | 7366 → 6498 | 2/1/1/0 |
| graph | 4265.5 ±16.9 → 2758.1 ±46.3 (-35.3%) | 1432.1 → 1127.8 | 1 | 9/1/7 | 10161 → 10417 | 1/1/0/4 |
| dirty | 3208.1 ±33.9 → 1943.5 ±16.8 (-39.4%) | 399.5 → 315.6 | 1 | 6/1/4 | 7357 → 6473 | 0/0/0/2 |
| after-apply | 3338.6 ±15.5 → 1993.7 ±24.6 (-40.3%) | 476.2 → 371.6 | 1 | 6/1/4 | 7362 → 6477 | 1/1/0/1 |
| read-review | 3336.4 ±4.2 → 1965.5 ±20.4 (-41.1%) | 470.1 → 330.6 | 1 | 6/1/4 | 7363 → 6606 | 1/1/0/0 |
| followup | 3981.5 ±8.4 → 2245.9 ±29.0 (-43.6%) | 1149.4 → 597.3 | 1 | 7/2/5 | 10436 → 8506 | 1/1/0/1 |
| discussion | 3138.7 ±20.0 → 1808.8 ±19.0 (-42.4%) | 370.0 → 266.9 | 2 | 8/1/6 | 7839 → 6687 | 0/0/0/0 |
| failure | 1706.7 ±12.7 → 1234.3 ±3.4 (-27.7%) | 0.0 | 1 | 3/0/1 | 2469 → 2362 | 0/0/0/0 |
| fallback | 2227.8 ±18.0 → 1625.9 ±7.9 (-27.0%) | 0.0 | 1 | 5/1/3 | 5478 → 5264 | 0/0/0/0 |
| answer | — → 1233.7 ±4.0 | — → 0.0 | — → 1 | — → 3/0/1 | — → 2362 | — → 0/0/0/0 |
| blocked | — → 1737.0 ±10.0 | — → 87.9 | — → 2 | — → 6/1/4 | — → 6576 | — → 2/0/0/0 (생략 2) |
| agreement | — → 1624.2 ±8.5 | — → 71.1 | — → 2 | — → 6/1/4 | — → 5529 | — → 0/0/0/0 (생략 2) |

### 동일 길이 작업 1명 vs 독립 개발자 3명 (실제 Git, 250ms, 5회 교차)

최종 실행기에서 각 위임 작업의 응답 지연만 250ms로 고정하고 1명과 독립 개발자 3명을 번갈아 5회 측정했다. 괄호는 `최솟값~최댓값, σ`다.

| 작업 수 | 전체 wall ms | 작업 경과 ms | 작업 누적 ms | 중첩 ms | peak | 계획 / 검토 ms |
|---|---:|---:|---:|---:|---:|---:|
| 1명 | 2101.7 (2037.6~2503.9, σ 189.3) | 513.2 (475.2~519.9, σ 19.6) | 513.2 | 0.0 | 1 | 933.0 / 217.0 |
| 3명 | 2271.4 (2245.5~2286.7, σ 17.6) | 627.8 (623.5~634.3, σ 4.1) | 1739.0 | 579.6 | 3 | 932.5 / 218.1 |

- **병렬성 비율**: 3명 작업 경과는 1명의 **1.22배**, 3명 누적의 **0.36배**다. 계획(933.0 vs 932.5ms)과 검토(217.0 vs 218.1ms)는 작업 수와 무관하게 일정했다.
- **동기화 및 결과 검증**: 3명 실행 매회 모의 CLI 3개가 모두 동일 파일 배리어(`scale3`)에 도달(`barrier_ok` 3건)하고 `W1.txt`, `W2.txt`, `W3.txt`가 원본 저장소에 정확히 반영됐음을 확인했다.

### 긴 목표 바이트, 회귀 및 호출·세션 검증

- **긴 목표(`--goal 12000`, 모의 Git, 1회 교차)**: 요청 바이트 합은 `direct` `26620 → 26513`, `followup` `46436 → 44506`, `discussion` `79839 → 78687`B였다. 중간 버전에서 목표를 앞뒤 512자로 줄였던 최적화는 문맥 압축 후 중간 요구사항·검증 조건 누락을 막기 위해 마지막 안전성 수정에서 의도적으로 제거했다. 이에 따라 `direct`·`followup`의 바이트 절감 폭이 줄었고, `graph`의 짧은 요청 바이트는 검증 지침과 `later` 변경 보고 추가로 `10161 → 10637`B(+476B) 소폭 증가했다.
- **호출 수 및 신규 단축 경로**: 원본과 공통인 12개 사례에서 CLI 기동(`starts`), 세션 재개(`resumes`), 호출 수(`calls`)는 원본과 동일하다. 신규 경로에서는 읽기만으로 답하는 `answer`가 1회(vs `direct` 2회), 첫 선택이 일치한 `agreement`가 4회(vs `discussion` 6회), `blocked`가 종속 작업 2개를 생략해 4회(vs 6회)로 줄었다.
- **세션 재사용 및 역할 확인 (`lifecycle.py`, 13/13 통과)**:
  - 동일 대화 3회 반복(`repeat`)에서 CLI 기동 수는 `4 → 3 → 3`회(초회 probe 후 유효 캐시 재사용)였다.
  - `codex_role`은 새 확인 → 캐시 적중 → 로그인 파일 변경 후 새 확인 → 적중 순으로 동작했고, 프로젝트 keyring 지정 시 캐시를 쓰지 않았다.
  - `session`은 동일 범위 재작업에서 세션 재개 3회(`resumes: 3`), `review`는 독립 읽기 검토에 작성자 세션을 넘기지 않음, `brief`·`refused`·`edited`·`account`·`died`는 격리 사본·재개 거부·파일 외부 수정·계정 변경·중단 시 새 세션+요약 전환을 확인했다.

### 독립 안전성 검토 결과

최종 코드와 단위·시나리오 검사를 직접 검토해 권한, 자동 적용, 사용자 파일·인덱스 보존, 실패 복구, 세션 분리, 목표·검증 요구 보존을 확인했다. 특히 이전 독립 감사에서 지적된 결함 5건이 모두 수정되고 회귀 검사가 갖춰졌음을 확인했다.

| 영역 | 확인된 동작 및 수정 사항 | 근거 |
|---|---|---|
| 읽기 권한·격리 | `plan`·`propose`·`review`·읽기 `work`는 항상 `Mode::Ask`+`read_only=true`를 요청. Agy는 `--sandbox`·`plan` 모드를 강제(실패 시 중단), Grok은 `yoloMode`/`autoMode` 모두 `false` 및 권한 요청 자동 거부. 읽기 미보장 CLI는 격리 시 사본에서 실행하고 수정본을 원본에 반영하지 않음. | [worker.rs](src/jobs/worker.rs), [acp.rs](src/providers/acp.rs), [providers/mod.rs](src/providers/mod.rs), `s10_unreliable_read_cli` |
| 읽기 전용(`0444`) 롤백 | `copy_entry`가 열린 `output` 핸들에서 `set_modified`를 `set_permissions`보다 먼저 실행해 `0444` 파일과 후속 `0555` 실패 조합에서도 내용·시각·권한을 복원하고 재적용 가능 상태를 유지. | [workspace.rs](src/git/workspace.rs), `a_write_that_fails_halfway_is_undone` |
| 매니저 복구 `busy` 경합 | `integrate`가 잠금 안에서 원본(`source`)과 사본(`path`)의 쓰기 경합을 재확인. 복구(`Apply::Recover`) 중 일시적 `busy`는 `pending`을 지우지 않고 허위 `conflict` 없이 재시도. | [workspace.rs](src/git/workspace.rs), [scheduler.rs](src/jobs/scheduler.rs), `recovery_retries_busy_source_and_copy_without_reporting_a_conflict` |
| Dirty 디렉터리→파일 교체 | 임시 인덱스 `Index::update`가 디렉터리와 파일을 분리(`--force-remove` 후 `--add --remove --replace`)해 미커밋 저장소에서 `dir/a` 삭제→`dir` 파일 교체를 정상 적용하며 기존 하위 파일 외부 수정·새 무시 파일은 충돌로 보호. | [git.rs](src/git.rs), `dirty_directory_replacement_preserves_unrelated_and_new_files` |
| 고아 사본 회수 | 매니저 교체·중단 시 `settle`과 `git::untouched`가 세대·작업 종료 상태를 확인하고 빈 사본·부분 체크아웃·미변경 사본만 `clean`으로 정리해 대화 삭제 영구 차단을 해소. 편집·무시 파일이 있는 사본은 유지. | [workspace.rs](src/git/workspace.rs), [scheduler.rs](src/jobs/scheduler.rs), `replacement_manager_settles_only_abandoned_copies_without_edits` |
| 결과·선택지·목표 보존 | `outcome()`이 `Blocked,`·`Blocked-user`·`Blocked (legacy)`·`Blocked.example` 및 512자 초과 잘린 단문 오탐을 방지. `agreed()`가 `C`와 `C#`을 구분. 긴 목표는 `plan`·`review`·`main`과 CLI 전환 인계에서 전문 유지. | [prompt.rs](src/jobs/prompt.rs), [scheduler.rs](src/jobs/scheduler.rs), [rules.rs](src/jobs/rules.rs), `jobs::tests` |

### 실제 실행한 검사 및 미실행 범위

| 검사 | 결과 |
|---|---|
| `cargo test --locked -p dgl-vibe` | 통과: 유닛 138개, 통합 3개(`direct`, 실제 Git `graph`, `verify_scenarios.py` 20/20). 실패·ignore 0 |
| `python3 -I crates/dgl-vibe/src/jobs/worker/lifecycle.py target/debug/dgl-vibe --repeat 1` | 통과: 13/13 체크 및 `repeat` CLI 기동 `4 → 3 → 3` |
| `cargo clippy --locked -p dgl-vibe --all-targets -- -D warnings` & `cargo fmt --check -p dgl-vibe` | 통과 |
| `cargo check --locked -p dgl-vibe --target x86_64-pc-windows-gnu` | 통과 |
| `cargo test --locked -p dgl-core vibe` | 통과: 63개 통과, 0 실패 (격리 SSH 1개 예상 ignore) |
| `cargo test --locked -p dgl-desktop vibe` | 통과: 105개 통과, 0 실패 (SSH/Keychain 3개 예상 ignore) |
| `DGL_VIBE_TEST_BINARY=$PWD/target/debug/dgl-vibe python3 -m unittest scripts.tests.test_vibe -v` | 통과: 독립 tmux 서버 CLI 통합 38/38 |
| 교차 벤치마크 (`compare_bench.py`) | 통과: 실제 Git 15개(60ms), 실제 Git `graph`·`dirty`(1000ms), 모의 Git 15개(60ms), `--goal 12000` 3개, `--scaling` 5회 |

- **미실행 범위 (성공으로 주장하지 않음)**:
  - `./gradlew :app:desktopTest --tests kim.jujin.dglc.VibeWorkspaceTest`: 현재 셸 환경에 Java Runtime 미설치로 미실행.
  - 격리 OpenSSH 통합 검사(`vibe_host_consent_and_handoff`, `project_editor_round_trip`, `import_live_ssh_session`), Android 에뮬레이터/실기 계측, Windows 네이티브 MSVC/DPAPI/GUI 실행, 실제 유료 모델 CLI 호출 및 토큰 과금 측정.

### 남은 한계

- **격리·권한**: 스냅샷을 만들 수 없으면 원본 작업을 직렬화한다. 경로 선언은 자동 적용 조건이며 OS 수준 파일 격리가 아니다. Agy·Grok은 제한을 요청해도 모든 외부 도구 동작을 OS 수준으로 보장하지 못한다.
- **파일·원본 보호**: 민감 파일 차단은 이름 기준이므로 다른 이름의 비밀은 스냅샷 Git 객체에 남을 수 있다. 외부 편집기의 최종 확인 직후 쓰기와 `git apply`를 원자적으로 묶을 수 없으며, 격리 사본과 임시 스냅샷 객체는 자동 삭제하지 않는다. Windows 네이티브의 읽기 전용 파일 복구와 재분석 지점 동작은 실기 검증 대상이다.
- **복구·계측**: 강제 종료 시 아직 저장되지 않은 계측 구간은 유실되며 SQLite 잠금 획득 대기 시간 자체는 분리 계측하지 않는다.
- **모델 응답 의존성**: 첫 줄의 `blocked` 판정, 토론 선택지 일치, 필수 검증·토론 계획 수립은 공급자 응답 형식과 모델 판단에 의존한다.

---

## 최적화 뒤의 실행 경로

- **격리**: 미커밋 변경과 앞서 적용한 결과를 스냅샷 커밋으로 묶어 사본의 기준으로 쓴다. 의존 작업과 dirty 상태도 격리하므로 A→B/C/D→E의 B/C/D가 겹친다. 격리할 수 없으면 `sequential` 이벤트의 `exchange.reason`에 사유를 남기고 원본에서 순차 실행한다. 스냅샷 커밋은 어느 브랜치에도 없다.
- **라운드 종료**: 자동 적용 중인 변경이 폴더에 들어온 뒤 메인 `review`를 추가한다. 작업 하나가 끝날 때마다 메인을 부르지 않는다.
- **막힌 작업**: 보고 첫 줄이 명확한 `blocked` 상태 표기이면 그 작업에 의존하는 작업을 실행하지 않고 `stopped`(`skipped="blocked"`)로 둔다. 일반 문장이나 잘린 단문은 `blocked`로 오인하지 않는다.
- **토론**: 2단계에서도 메인이 고를 때만 연다. 첫 차례는 서로의 의견 없이 동시에 말한다. `options`를 준 토론에서 첫 줄의 선택이 모두 정확히 같으면 두 번째 차례를 생략한다(`skipped="agreement"`). `options`가 없으면 요청한 차례를 그대로 실행한다.
- **즉시 답변**: 계획 단계에서 읽기만으로 답할 수 있으면 `{"complete":"…"}`로 끝낸다. 사용자가 승인한 플랜은 실행해야 하므로 이 형식을 거부한다.
- **DB 잠금**: 격리 검사, `git::review`, `git::apply`의 준비, 프롬프트용 저장소 조회, 고아 사본 검사(`git::untouched`)는 잠금 밖에서 수행하고 마지막 비교와 쓰기만 잠금 안에서 재검증한다.
- **매니저 대기**: 자식 종료는 25ms, 다른 연결의 커밋은 `PRAGMA data_version`으로 100ms 안에 감지한다. 변화가 없으면 1초마다 본다.
- **probe**: 메인 CLI를 시작하면서 역할 공급자를 최대 3개까지 병렬 확인하고 유효한 캐시만 재사용한다.
- **프롬프트·인수인계**: 동일 실행·공급자·폴더·세션을 재개할 때 반복 규칙과 작업 명세를 줄이지만, 긴 목표는 `plan`·`review`·`main`과 CLI 전환 인계에서 전문을 유지한다. 4096자를 넘는 토론 발언만 반복 시 256자로 줄인다. 메인 `review`의 `reports[]`와 후속 작업의 `dependencies[]`는 `id, role, access, report, files, tools{done,failed}, workspace, outcome, cut, skipped`와 변경 추적 `later`를 제공한다.

## 후속 작업에서 쓸 인터페이스와 구간 해석

러너에 `{"op":"snapshot","project":"<project>","conversation":"<conversation>","metrics":true}`를 한 줄로 보낸다. 선택한 대화의 최신 `run`만 다룬다. Rust 진입점은 [`crate::metrics::snapshot(db: &Db, run: &Value, tasks: &[Value]) -> Result<Value>`](src/metrics.rs)이다. [호스트](src/host/snapshot.rs)가 읽기 트랜잭션 안에서 디코딩한 `state.tasks`를 넘긴다. `summary` 모드, 대화나 실행이 없는 경우, 옵션 생략 시 `metrics` 필드가 없다. 옛 실행은 `metrics: null`이다.

- `metrics.version=1`, `run, userSeq, started, ended, sampled, elapsedMs, complete, running, calls, observedCalls, steers, resumes, tokens, fallbacks, execution, stages, phases, tasks`. 시각은 Unix 초, 기간은 ms이다. `started`는 `user` 이벤트 시각이고 `ended`는 실행이 종료 상태가 된 트랜잭션 안의 시각이다. 진행 중에는 `sampled`까지 계산한다.
- `metrics.tasks[task.id]`에 `created, started, finished, waitMs, waits, admitMs, executionMs, isolateMs, applyMs, spend, spans`가 있다. `spans[]` 각 항목은 `kind, at, ms, error` 및 해당 시 `agent`, `start.resume`, `prompt.{bytes,calls,steers,waits}`, `fallback.reason`을 갖는다. `error`는 성공 시 null이다. `tokens`는 `{input,cached,output,reports}`, `spend[]`는 `{task,agent,model,input,cached,output}`이다.
- `execution`, `phases[kind]`, `stages[]`의 공통 필드는 `at, until, elapsedMs, busyMs, overlapMs, sumMs, peak`이다. `stages[]`는 `round, kind, turn, stage`로 묶는다. `[at, until)` 구간을 사용하며 `elapsedMs`는 첫 시작~마지막 종료, `busyMs`는 하나 이상 활성, `overlapMs`는 둘 이상 활성, `sumMs`는 개별 기간 합이다. `execution.peak`는 동시 배정 작업 수, `phases.prompt.peak`는 동시 프롬프트 구간 수의 최댓값이다.
- `waits` 키는 `queue, approval, depends, review, slots, writer`이며 각 값은 누적 ms다. 워커 구간은 `probe, routes, isolate, baseline, spawn, start, context, prompt, close, fallback, changes, gitReview, apply, check, lineage, recover`를 기록한다.
- `calls`는 `Session::send`의 파이프 쓰기 성공(`turn/start`, 최초 Claude `user`, ACP `session/prompt`) 기준이며 probe·제어·쿼터 조회와 공급자 내부 호출은 제외한다. `complete=false`이거나 `calls`가 null이면 최종 합계로 쓰지 않는다.
- [`schema.sql`](src/schema.sql)의 `run_timing`과 `task_timing`에 저장하며 요청 본문·응답·작업 폴더·세션 ID는 계측 테이블에 저장하지 않는다. 대화 삭제 시 함께 삭제된다.
