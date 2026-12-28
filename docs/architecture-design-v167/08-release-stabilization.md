# V167 최종 안정화와 검증 절차

R167-S04~06의 대상은 기존 `list[str]` 코드 생성과 릴리스 증거다. 공식 개발 기준선은 V166이다.

**최종 후보는 요청된 정량·의미론·메모리 안전성 게이트를 모두 통과했다. V167 릴리스 재심사를 요청한다.** 후보 SHA-256은 `e4d26a259b5a507a17872f493d32763c9f543a352fe19b64cc165088996784c6`이다. V166이 공식 기준선이며 V168은 착수 보류다.

## R167-S05 사전 확정 측정 절차

기존 원표본과 확인 표본을 보존한다. 대상은 두 표본군을 사용한 뒤에도 미확정인 일곱 CPU 사례다. 직전 비교에 실제 적용된 입력 크기, 최소 순 CPU 시간, ELF와 표준 출력을 사용한다. 입력을 확대한 `dict-function-return`은 기존 확인 입력을 사용한다. 각 사례는 순 CPU 시간 최솟값이 200ms에 이르도록 직전 유효 표본에서 계산한 최소 짝수 실행 횟수를 한 페어로 묶는다. 판정 시에는 개별 실행에 적용된 기존 최소 시간과 페어당 각 그룹의 순 CPU 시간 150ms를 적용한다.

환경은 Linux x86-64와 CPU 3 고정이다. 컨테이너 CPU 할당량은 한 코어이므로 측정 중 같은 컨테이너에서 빌드나 다른 벤치마크를 실행하지 않는다. `posix_spawn`과 `wait4`로 동일한 입력 및 출력 경로를 사용하고, 부하 없는 실행의 사용자·시스템 CPU 시간을 부하 실행의 CPU 시간에서 차감한다. 그룹과 `0`/부하 실행 순서는 교대한다. 자식 프로세스 환경은 `LC_ALL=C`, `TZ=UTC`, `PATH=/usr/bin:/bin`이다. 모든 실행의 부하, 종료 코드, 출력 해시, 사용자·시스템·벽시계 시간 및 실행 순서를 보존한다. 페어의 극단값을 제외하지 않는다.

사례마다 16페어의 A/A에서 두 그룹에 동일한 V166 실행 파일 경로를 사용한다. 중앙값 비율의 4,000회 재표집 95% 신뢰구간이 `1/1.05` 이상, `1.05` 이하일 때 5% 분해능을 확인한 것으로 판정한다. 이 조건을 충족한 사례마다 동일한 절차로 16페어의 A/B를 수행한다. A/B는 승인 V166 ELF와 최종 후보에서 재빌드한 ELF를 비교하며, 비율 상한 105% 이하를 통과 조건으로 적용한다. A/A 또는 A/B가 해당 기준을 입증하지 못하면 미확정으로 남긴다. 기존 62개 CPU 및 68개 RSS 결과를 재사용하는 조건은 최종 후보 ELF와 해당 계측 ELF의 해시 일치다.

## R167-S04 사전 확정 측정 절차

기존 `replace-self` 소스, 입력 크기, Rust 대조군을 사용한다. 실제 코드 변경이 있는 후보의 생성 코드를 기록한 뒤 교대 실행 15페어를 측정한다. 최소 순 CPU 시간은 기존과 동일한 20ms다. 기준을 걸치는 경우 동일 후보에서 15페어를 한 번만 더 측정하고 30페어 전체로 판정한다. 이전 후보의 30페어와 최종 후보의 표본은 각각 보존한다.

새 후보의 기존 입력에서는 순 CPU 최솟값이 19.672ms였다. 기존 입력의 표본 15페어를 보존하고, 같은 pyrustc 및 Rust ELF에 입력 반복 수를 두 배인 32,000,000으로 늘려 15페어를 한 번 측정한다. 두 ELF의 동일 입력 및 출력 비교와 최소 순 CPU 20ms를 적용한다. 원래 입력의 시간 미달 표본과 확대 입력 표본은 각각 기록한다.

## R167-S04 구현 결과

기존 최적화 IR의 반복 경로에는 정적 슬롯의 디스크립터에서 본문 주소를 읽고 40B 접두 위치를 다시 계산하는 연산이 두 번 있었다. 두 슬롯 쓰기 중 하나는 자기 대입이었다. 새 코드는 우변 읽기가 성공했을 때 얻은 불변 디스크립터를 대입에 전달한다. LLVM은 같은 주소에 같은 값을 쓰는 자기 대입을 제거하고, 다른 슬롯에 쓰는 경우 한 번의 포인터 읽기와 쓰기를 생성했다. 우변과 대입 대상의 평가 및 범위 검사는 기존 MIR 경로에서 수행된다. 대상 평가 중 리스트가 바뀌는 경우에는 앞서 읽은 문자열을 보존한다.

| 교체·자기 대입 | 결과 |
| --- | ---: |
| 16,000,000회 이전 후보 순 CPU 중앙값 | 33.885ms |
| 16,000,000회 새 후보 순 CPU 중앙값 | 20.467ms |
| 32,000,000회 보완 표본의 최솟값 | 38.341ms |
| 실용 Rust 대비 CPU 효율 95% 신뢰구간 | 145.68~156.40% |
| 실용 Rust 대비 최대 RSS 비율 상한 | 75.71% |

[이전 후보 원표본](../../target/native-v167/product-layouts/final-check/confirmation/results.json) · [새 후보 동일 입력](../../target/native-v167/stabilization/final/replace-self/results.json) · [확대 입력 판정](../../target/native-v167/stabilization/final/replace-self-duration/results.json) · [최적화 IR](../../target/native-v167/stabilization/final/replace-self/replace-self.opt.ll) · [O0·O2 최초 오류 확인](../../target/native-v167/stabilization/final/evaluation-order/results.json)

## R167-S05 A/A 및 A/B 결과

| 워크로드 | 동일 ELF A/A 95% 구간 | V166 대비 후보 A/B 95% 구간 |
| --- | ---: | ---: |
| `scalar-record-update` | 99.29~103.23% | 98.46~101.07% |
| `string-borrowed-slice-length` | 97.51~101.99% | 98.28~102.69% |
| `dict-random-read` | 96.84~100.62% | 97.01~102.19% |
| `dict-alias` | 96.21~101.19% | 98.89~103.56% |
| `dict-function-return` | 98.66~104.14% | 97.06~104.68% |
| `long-independent-invocations` | 99.39~101.70% | 98.95~101.87% |
| `long-permuted` | 98.94~102.26% | 98.50~101.89% |

일곱 A/A 구간 모두 5% 분해능 조건을 통과했다. 동일 ELF에서도 개별 페어 비율은 전체 89.19~133.13%에 걸쳤고, 사례별 절대편차 중앙값은 1.37~2.39%p였다. A/B의 개별 페어 비율은 79.10~140.46%에 걸쳤고, 사례별 절대편차 중앙값은 1.39~3.95%p였다. 모든 페어를 포함한 A/B 구간 상한은 105% 이하였다. A/A와 A/B 각 측정 구간에서 컨테이너 CPU 할당량에 따른 제한 횟수 증가분은 0회였다.

71개 ELF 가운데 `scalar-empty`는 메모리만 판정했고, 기존 `long-lookups` 실행 파일의 CPU는 승인된 별도의 독립 호출 실행 파일에서 측정했다. `scalar-checked-int`, `scalar-strict-float`, `scalar-call-chain`은 CPU 판정 대상이었다. 따라서 원래 승인 ELF 동등성은 71종, 시간 게이트는 CPU 69건과 RSS 68건이다. 독립 호출 실행 파일도 별도 재빌드했다.

[최초 표본](../../target/native-v167/product-layouts/v166-relative/relative.json) · [기존 확인 표본](../../target/native-v167/product-layouts/candidate-final/v166-relative/relative.json) · [A/A 원자료 및 환경](../../target/native-v167/stabilization/v166-aa/results.json) · [A/B 원자료 및 환경](../../target/native-v167/stabilization/final/v166-ab/results.json) · [승인 ELF 대조](../../target/native-v167/stabilization/final/v166-elf/regression.json)

## R167-S06 안전성과 계측 증거

- 전달 경계에서 스트라이드와 함께 레이아웃 구분자를 검사한다. `Static8`과 `Whole8`을 강제로 연결한 MIR 테스트를 거절했다. `Packed24`의 길이 29비트, 보조 값 30비트 및 종류 5비트의 초과 입력을 거절했고, 표현 범위를 입증할 수 없는 큰 원본 사례는 제품에서 `Wide40`으로 빌드됐다.
- `Range16`의 중첩 슬라이스와 원본 수명을 차등 실행 및 sanitizer에서 검증했다. 큰 원본의 작은 범위는 독립 복사 후 리스트를 해제하기 전에 원본 해제가 완료됨을 실패 주입 테스트에서 확인했다. 제품의 대형 원본 부분 보유 워크로드 최대 RSS 중앙값은 3.12MiB, 실용 Rust 대비 상한은 85.84%였다.
- 최종 ELF를 생성한 LLVM IR의 연산 지점에 별도 계측을 삽입하고 원본과 동일한 출력을 확인했다. 512회 실행에서 정적 저장은 retain·release 모두 0회였다. 개별 소유 저장은 인라인 소유 의무 이전 512회, 추가 본문 복사 0B였다. 전체 공유 저장은 인라인 retain 512회 및 C의 실제 공유 release 514회였고, 그중 2회는 생성 코드에서 직접 요청한 루트 해제였다. 제거 요소 반환은 인라인 `pop` 512회와 중간 슬롯 이동 2,048B를 기록했다. 계측 실행 종료 시 미해제 할당은 0개였다.
- 공유 카운터 포화, 부분 초기화, 재할당 실패와 `pop`의 토큰 이전을 ASan·UBSan·LeakSanitizer로 검증했다. 단위·MIR 43건, 참조형 리스트 CPython 차등·sanitizer 84회와 진단 3건을 통과했다. V166 문자열 딕셔너리 차등·sanitizer 84회와 진단 4건, 컴파일러·브리지 계약 107건, 반복과 최초 오류 56건, V159 회귀 228건을 통과했다. FastAPI 호환 경로 TCP 응답 8건도 일치했다.
- 순수 소유 리스트 ELF의 동적 연결은 `libc.so.6` 한 개였으며, TLS는 0B이고 호환 런타임 연결 기호는 0개였다. 대표 앱 빌드 추적에서 `rustc` 실행 및 Rust 소스 파일 접근은 각각 0회였다.

[인라인 연산 계측 및 해시](../../target/native-v167/stabilization/final/telemetry/results.json) · [참조형 리스트 계약 결과](../../target/native-v167/stabilization/final/contracts/contracts.json) · [앱 빌드 추적](../../target/native-v167/stabilization/final/app-build.log) · [후보·계측 ELF 연결 목록](../../target/native-v167/stabilization/final/release-evidence.json)

## 최종 게이트

| 항목 | 결과 |
| --- | --- |
| 실용 Rust 대비 신규 CPU | 13/13 통과, 최저 하한 93.16% |
| 실용 Rust 대비 신규 RSS | 13/13 통과, 최대 상한 99.42% |
| 동일 C 저장소 Rust 대비 CPU·RSS | 각각 4/4 통과 |
| V166 상대 CPU | 69/69 통과, 최대 상한 104.96% |
| V166 상대 RSS | 68/68 통과, 최대 상한 107.90% |
| 승인 V166 ELF 동등성 | 71/71 일치 |
| 신규 계측 항목의 ELF 동등성 | 19/19 일치. 실용 Rust 13종, 동일 C 저장소 4종, 별도 독립 호출 2종 |
| V159 호환성 | 228/228 통과 |
