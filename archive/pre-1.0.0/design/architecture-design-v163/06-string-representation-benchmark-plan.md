# V163 문자열 표현 검증 계획

## 1. 독립 실험의 역할

독립 Rust 프로브는 동일한 데이터와 사용자에게 보이는 결과를 갖는 네 가지 표현을 한 프로그램에서 비교한다. 사용한 실행 환경은 Debian Bookworm Linux x86-64, Rust 1.100.1 릴리스 최적화 빌드, CPU 한 코어다. 기존 제품의 문자열 릴리스 원자료와 실험 수치는 분리한다. 실험의 Rust `Text`는 안전한 `String`, `Vec` 및 대여를 사용하며 pyrustc의 새 LLVM 코드 생성이나 ABI를 재현하지 않는다.

| 항목 | 독립 실험 방법 |
| --- | --- |
| 기존 의미 | 기존 신규 문자열 9종에 대응하는 출력 또는 체크섬을 먼저 보존된 V163 ELF와 대조한다. 모든 표현에서 같은 stdout SHA-256을 요구한다. 기존 ELF 확인은 소규모 입력으로 수행한다. |
| 본체 프로그램 | ASCII·Latin-1·한글·이모지 연결, 기존 적중 검사 인덱싱, 작은 반환 슬라이스, 대여 슬라이스 길이, UTF-8 출력, 대형 혼합 동시 생존 케이스를 그대로 유지한다. |
| 추가 프로그램 | 바이트 커서/고정 폭 순차 순회, 증가하는 첨자의 순차 조회, 16,384 코드 포인트의 재현 가능한 의사 난수 임의 첨자, 동적 UTF-8 본문 및 인덱스 생성, 인덱스를 전혀 읽지 않는 연결과 길이 조회를 실행한다. 인덱스만 생성하는 추가 미세 실험도 포함한다. |
| 표 간격 비교 | 코드 포인트 간격 16·32·64·128·256과 오프셋 4·8바이트 조합을 비교한다. 최대 주소 경계는 실제 4GiB를 할당하는 대신 `UINT32_MAX`와 `UINT32_MAX+1`에 대한 별도 단위 검증으로 확인한다. |
| 분해 측정 | 슬라이스 경계, 8B 할당·해제, 8B 복사, 독립 구조체 반환, 코드 포인트 디코딩 및 UTF-8 폭 계산을 따로 실행한다. UTF-8 출력은 바이트 생성, 이미 만든 UTF-8의 출력, 전체 출력 및 시스템 호출 수를 분리한다. 독립 실행의 CPU 시간은 서로 중첩될 수 있다. |
| CPU와 RSS | 독립 프로세스마다 CPU는 `CLOCK_PROCESS_CPUTIME_ID`, 최대 RSS는 `/proc/self/status`의 `VmHWM`을 사용한다. 워크로드당 표현 실행 순서를 무작위로 섞은 9쌍을 측정한다. JSON은 각 표본, 중앙값과 페어 비율의 부트스트랩 구간을 담는다. |
| 실제 저장량 | 논리 본문과 인덱스 바이트, 12개 동시 보존을 별도 기록한다. Rust 할당기 추적을 켠 전용 실행에는 누적 요청량, 피크 생존 할당 요청량, 할당·해제 횟수, 본문 쓰기를 기록한다. 할당기 메타데이터와 RSS는 그 측정값에 포함되지 않는다. |

측정 CPU 구간은 프로브의 입력 UTF-8 원본을 구성한 직후부터, 입력의 선택 표현 생성, 연산 및 소유 데이터의 정리까지 포함한다. 최종 체크섬 출력과 메트릭 수집은 구간 밖이다. 실제 `print`를 측정하는 경우 매 줄 stdout 쓰기와 flush를 구간에 포함한다. 시험용 UTF-8 원본은 입력으로 유지되며, 고정 폭과 혼합 정책의 원본 변환도 구간에 포함된다. 작은 케이스의 RSS는 같은 프로브 ELF의 고정 비용이 지배하므로 바이트 계측을 함께 본다. CPU 시간이 아주 짧은 미세실험은 방향을 확인하는 데 사용한다.

희소 인덱스 프로브는 비ASCII이며 코드 포인트 수가 간격보다 큰 경우 처음 만들 때와 연결이 끝날 때 표를 즉시 다시 만든다. ASCII에는 표가 없으며, 실험의 혼합 정책은 임의 첨자ㆍ인덱스 생성 케이스에서만 표를 택한다. 고정 폭과 UTF-8을 혼용해 연결하는 제품 코드, 동적 표현 교체, 공용 헤더 단일 할당, LLVM ABI의 비용은 독립 프로브에 포함되지 않는다.

## 2. 승인 이후 제품 검증 절차

1. 후보 ABI를 별도 레이아웃 프로브와 LLVM DataLayout으로 교차 확인한다. 정적, 대여, 소유, 빈 결과, 혼합 반환에서 LLVM 어셈블리와 오브젝트를 확인한다. 확정 표현에서 불필요한 분기나 헤더 물질화를 검출한다.
2. CPython 3.14.8과 동일한 코드 포인트 결과를 검증한다. 매우 큰 음수 인덱스, 두 폭의 교차 비교, 빈·겹치는 슬라이스, 결합 문자, ZWJ, 내장 NUL, 서로게이트, 고정 UTF-8 출력 오류와 최초 오류 위치를 포함한다.
3. 임시 인자에서 대여 반환, 소유 결과에서 독립 사본, 슬라이스의 루트와 인덱스 공동 수명 및 빈 뷰의 실제 해제를 검증한다. 잘못된 UTF-8 경계·표 길이·32비트 범위·정렬·검증 근거, 주소 범위를 벗어난 가상 포인터는 MIR 부정 테스트로 다룬다. 새 제품의 생성 LLVM 및 C 코드 모두를 ASan·LeakSanitizer에 포함한다. 표 또는 할당 실패가 처음 일어나는 시점에 기존 자원을 정리하는지 주입 검증한다.
4. 기존 신규 문자열 9종을 최종 Linux ELF로 모두 재측정한다. 같은 폭 Rust, 실용 UTF-8 Rust와 동일 간격·동일 오프셋 및 동일한 인덱스 생성 정책을 사용하는 Rust를 대조군으로 둔다. 출력은 같은 바이트와 flush 계약을 사용한다. 순차 인덱싱과 무작위 인덱싱, 표 생성, 표가 필요 없는 프로그램의 결과를 덧붙인다.
5. 승인된 V162 ELF 기준 CPU 10종과 RSS 8종, 의미론 및 ABI, 기존 V159 회귀 및 FastAPI TCP 동등성을 다시 실행한다. 성능과 메모리를 별도 계측 실행으로 측정한다. 생성물과 기록에는 적용한 표현 정책, 타깃, LLVM, Rust 및 리비전을 함께 기록한다.

| 릴리스 게이트 | 임계값과 판정 |
| --- | --- |
| Rust CPU | 케이스별 `Rust CPU / 후보 CPU`의 95% 신뢰구간 하한 90% 이상 |
| Rust RSS | 케이스별 `후보 최대 RSS / Rust 최대 RSS`의 95% 신뢰구간 상한 120% 이하 |
| V162 회귀 | CPU 증가 상한 5%, 최대 RSS 증가 상한 10% |
| 순수 실행 | 정적 리터럴 및 검증된 대여 뷰의 객체 힙 할당 0회와 호환 런타임 서비스 0개. 제품 애플리케이션 빌드에서 Rust 코드 생성 및 `rustc` 0회 |
| 검증 | 기존 의미론과 ABI, 신규 Unicode 및 실패 경로, 메모리 안전 검증 통과 |

제품 측정은 이전 릴리스와 같은 기준을 사용해 단일 코어에서 최소 15쌍을 실행한다. 동등한 출력과 결과 사용 여부를 확인하고 시작 비용을 분리한다. 미달 항목은 평균으로 상쇄하지 않고, 경계에 걸친 신뢰구간과 매우 짧은 표본은 미확정으로 기록한다. 이번 독립 9쌍은 제품 릴리스 재심사에 사용할 합격 자료가 아니다.

## 3. 다시 실행할 자료

- 독립 Rust 소스 `docs/architecture-design-v163/experiments/string_repr.rs`
- 실행 및 판정 수집 `docs/architecture-design-v163/experiments/run_representation_review.py`
- 기존 제품 기준 `target/native-v163/string-performance-gate.json`, `target/native-v163/baseline-final/gate.json`, `target/native-v163/object-baseline-final/memory-benchmark.json`
- 독립 실험 원자료 `target/native-v163/representation-review/final-measurements.json`
- 동일 stdout 조건의 시스템 호출 추적 `target/native-v163/representation-review/output-v163.trace`, `output-fixed.trace`, `output-utf8.trace`

Linux에서 작업 폴더 루트를 기준으로 다음과 같이 재현할 수 있다.

```sh
out=target/native-v163/representation-review
src=docs/architecture-design-v163/experiments
mkdir -p "$out"
rustc -O --edition 2024 "$src/string_repr.rs" -o "$out/string-repr-probe"
python3 "$src/run_representation_review.py" "$out/string-repr-probe" \
  target/native-v163/string-bench-final "$out/final-measurements.json"
```
