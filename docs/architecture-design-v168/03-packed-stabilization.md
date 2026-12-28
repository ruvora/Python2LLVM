# V168 추가 안정화 결과

## 판정

Packed24 제품 경로와 추가 최적화를 검증했다. 신규 실용 Rust 비교는 CPU 8/13, RSS 13/13이다. 동일 C 저장소 비교는 CPU 11/13, RSS 13/13이다. 신규 CPU 기준이 남아 있어 정량 릴리스를 보류한다. 공식 기준선은 V167이다.

후보 컴파일러 SHA-256은 `b00a6aa0f639b69e170986afa82ba3c218f3f3a7ecf4156331131e93539c1141`이다. 신규 13종과 보완 측정을 포함한 15개 계측 기록을 후보에 연결했다. 누락 키 측정은 독립 호출 실행기의 컴파일러 생성 IR과 지원 객체까지 대조했다. [후보 해시](../../target/native-v168/packed-stabilization/release-review/compiler.sha256) · [계측 ELF 연결](../../target/native-v168/packed-stabilization/release-review/measurement-bindings.json)

## 제품 구현

- **R168-S06.** VerifiedMir가 도달 가능한 리터럴 초기화, 일반 대입, 순회 중 현재 행 교체에서 문자열 값의 최대 범위를 검사한다. 각 모듈은 참조형 딕셔너리에 공통 행 ABI를 쓴다. 모든 쓰기에서 길이·보조 필드 범위를 증명하면 Key24 + Packed24인 48B 행을 선택하고, 증명이 부족하면 Key24 + Wide40인 64B 행을 선택한다. 두 경우 모두 64B 안정 디스크립터와 기존 문자열 오류 ABI를 사용한다. 실행 중 레이아웃 전환은 없다. Packed24의 뷰 태그는 5비트, 길이는 29비트, 보조 값은 30비트다.
- **R168-S07.** 최대 64 코드 포인트의 정적 UTF-8 리터럴은 양쪽 슬라이스 경계를 테이블로 읽는다. 정적 조회 뷰의 해시 메모는 저장소의 실제 범위와 표현을 구분한다. 살아 있는 행과 사용 행이 모두 하나일 때는 문자열 동등성을 직접 판정해 해시와 버킷 탐색을 건너뛴다. Latin-1과 UTF-8의 비교는 ASCII 또는 코드 포인트의 UTF-8 인코딩을 검사한다. 일반 테이블은 SipHash-2-4와 프로세스별 시드를 쓴다. 교차 표현의 실용 Rust 대비 CPU 하한은 23.81%에서 138.65%로 올랐다. [단일 행 실험](../../target/native-v168/packed-stabilization/singleton-probe/results.json)
- **R168-S08.** 희소 순회와 압축은 활성 비트맵에서 다음 생존 행을 찾는다. 현재 행과 정적 값의 수명이 증명된 Packed24 교체는 LLVM에서 직접 기록하고, 이전 값이 소유 토큰을 가진 경우에만 정리한다. 삭제·재삽입과 순회 갱신의 실용 Rust 대비 CPU 하한은 35.13%에서 58.59%로 올랐다. 압축의 실용 Rust 대비 CPU 하한은 59.66%다. 압축 입력의 7쌍 보조 실험에서 선택적 캐시의 CPU 중앙값은 135.56ms, 전체 해시를 보존한 후보는 122.85ms였다. 실험 후보의 전체 캐시는 제품에 적용하지 않았다. [캐시 실험](../../target/native-v168/packed-stabilization/compact-cache-experiment/results.json)
- **R168-S09.** 새로 결합한 문자열의 짧은 범위를 딕셔너리에 바로 넣고 원본을 이후에 관찰할 수 없음을 증명한 경우, 필요한 범위만 쓰고 그 할당의 정리 책임을 값 슬롯으로 이전한다. 전체 결합의 할당 검사와 오류 위치는 유지한다. 원본을 이후에 읽거나 대입 대상 평가에 호출이 끼는 경우에는 원래 경로를 사용한다. 64회 삽입 계측에서 C의 문자열 본문 쓰기는 524,544B에서 128B, 요소 저장 중 추가 본문 복사는 128B에서 0B, 최대 생존 할당 요청량은 23,583B에서 12,365B로 줄었다. 값 64건을 이전했다. malloc 198회와 calloc 5회는 동일했다. [변경 전 계측](../../target/native-v168/packed-stabilization/refined/trace-with-string/results.json) · [최종 후보 계측](../../target/native-v168/packed-stabilization/slice-move/trace/results.json)
- **R168-S10.** 기존 누락 키 실측에는 매 호출 테이블 구성, 탐색, 원래 키와 줄 번호 반환, 독립 호출 실행기의 payload 소비가 포함된다. 실용 Rust 대비 CPU 하한은 43.39%다. 한 테이블을 재사용한 보조 실측의 하한은 45.71%였다. 테이블을 미리 만들어도 탐색과 오류 전달을 포함한 경로에 차이가 남았다. 진단 출력과 C 단계별 CPU를 별도로 기록했다. [오류 원자료](../../target/native-v168/packed-stabilization/release-review/error/results.json) · [테이블 재사용](../../target/native-v168/packed-stabilization/release-review/error-prebuilt/results.json) · [진단 출력](../../target/native-v168/packed-stabilization/release-review/error/diagnosis.txt) · [독립 단계](../../target/native-v168/packed-stabilization/final/phases/packed.csv)

동일 C 저장소 대조군은 각 앱이 쓰는 48B 또는 64B 지원 객체에 연결했다. 교차 표현 보완 사례에서 해당 앱이 정적 슬라이스 해시 메모를 쓰는 경우 일치 대조군에서도 같은 경로를 실행했다. 비교용 IndexMap은 기존 워크로드와 대조군을 유지했다.

## 신규 13종 개별 판정

CPU는 효율의 95% 신뢰구간 하한을, RSS는 비율의 95% 신뢰구간 상한을 표시한다. CPU 90% 이상, RSS 120% 이하가 각 사례의 기준이다. 최초 프로토콜은 15쌍을 사용한다. CPU 신뢰구간이 90%를 걸친 5개 비교에는 한 번의 15쌍 확인 표본을 추가해 30쌍으로 판정했다. †는 통합 신뢰구간이 90%를 포함하는 미확정이다. [확인 프로토콜](../../target/native-v168/packed-stabilization/release-review/confirmation/plan.json) · [일반 워크로드 확인](../../target/native-v168/packed-stabilization/release-review/confirmation/new/pooled.json) · [누락 키 확인](../../target/native-v168/packed-stabilization/release-review/confirmation/error/pooled.json)

| 워크로드 | 실용 CPU | 실용 RSS | 동일 저장소 CPU | 동일 저장소 RSS |
| --- | ---: | ---: | ---: | ---: |
| 대여 조회 | 110.48% | 76.35% | 125.83% | 76.26% |
| 동적 소유 키·값 삽입 및 성장 | 96.26% | 87.72% | 93.48% | 98.92% |
| 긴 문자열 조회 보완 | 779.68% | 75.21% | 1,238.27% | 79.36% |
| 고정 키 | 153.73% | 78.56% | 172.40% | 78.90% |
| 자기 대입 | 170.19% | 75.41% | 159.63% | 76.10% |
| 삭제·재삽입·순회 갱신 | 58.59% | 76.46% | 288.20% | 77.27% |
| 중복 키·함수 반환 | 64.30% | 76.06% | 103.05% | 76.22% |
| 공유 값 조회 후 보존 | 90.21% | 74.41% | 88.38%† | 77.25% |
| 다수 딕셔너리 동시 생존 | 88.90%† | 102.42% | 99.30% | 98.95% |
| 큰 원본의 작은 범위 저장 | 92.49% | 93.20% | 111.09% | 78.90% |
| 압축 | 59.66% | 76.43% | 86.61%† | 76.76% |
| 교차 표현 조회 | 138.65% | 76.50% | 265.16% | 75.99% |
| 누락 키·오류 payload | 43.39% | 83.75% | 96.40% | 82.37% |

긴 문자열 조회는 기존 75만 회 입력을 보존했다. 현재 후보의 16회 독립 호출 묶음이 20ms 순 CPU 하한에 미달해 별도 프로토콜에서 32회로 확대했다. 이때 후보의 최소 순 CPU 시간은 22.64ms였다. 기존 표본과 독립 호출 표본을 각각 보존했다. [기본](../../target/native-v168/packed-stabilization/release-review/core/results.json) · [확장](../../target/native-v168/packed-stabilization/release-review/new/results.json) · [긴 키 보완](../../target/native-v168/packed-stabilization/release-review/long-cross-resolution/results.json) · [교차 표현](../../target/native-v168/packed-stabilization/release-review/cross/results.json)

## 회귀 및 안전성

- V167 승인 ELF 90개가 후보에서 바이트 단위로 일치했다. 동일한 ELF의 상대 성능은 CPU 84/86, RSS 87/87이다. 최초 A/A가 5% 분해능을 확보하지 못한 두 사례는 고정한 4배 묶음으로 한 번 더 교정해 두 사례 모두 A/B를 통과했다. 최종 미확정은 `v165/dict-insert`와 `v165/dict-large`이며, CPU 시간 비율 상한은 각각 105.71%, 105.66%다. 통과한 사례의 최대 상한은 CPU 104.94%, RSS 109.20%다. [ELF 대조](../../target/native-v168/packed-stabilization/release-review/elf-audit/results.json) · [A/A](../../target/native-v168/packed-stabilization/relative-aa/results.json) · [A/B](../../target/native-v168/packed-stabilization/relative-ab/results.json) · [CPU 확인](../../target/native-v168/packed-stabilization/relative-confirmation/results.json) · [A/A 재교정](../../target/native-v168/packed-stabilization/relative-calibration-confirmation/results.json)
- 단위·MIR 48건, CPython 3.14.8 차등 및 sanitizer 실행 64회, 진단 3건을 확인했다. Wide40과 Packed24에서 C의 ASan·UBSan·LeakSanitizer, 실패 주입, 압축 이후 삽입 순서, 단일 행 조회, 압축 필드 경계와 슬라이스의 두 단계 할당 실패를 검증했다. [단위·MIR](../../target/native-v168/packed-stabilization/release-review/unit.log) · [차등·sanitizer](../../target/native-v168/packed-stabilization/release-review/contracts/contracts.json) · [저장소 실패 주입](../../target/native-v168/packed-stabilization/release-review/storage.log)
- Linux V159 테스트 234건을 네트워크 차단 상태에서 통과했다. 기존 FastAPI의 TCP 응답 8건과 실행 ELF가 승인 기록과 일치했다. 보호 파일 1,330개도 모두 일치했다. [Linux V159](../../target/native-v168/packed-stabilization/final/linux-v159-offline.log) · [FastAPI](../../target/native-v168/packed-stabilization/final/v159-fastapi/baseline-comparison.json) · [보호 파일](../../target/native-v168/packed-stabilization/final/protected-files.json)
- 정적 저장·단일 소유 삽입 계측에서 retain·release 및 요소 본문 복사는 0회였다. 생성 앱 빌드에서 Rust 컴파일러 호출은 없었다. [요소 계측](../../target/native-v168/packed-stabilization/release-review/trace/results.json) · [앱 빌드 호출 기록](../../target/native-v168/packed-stabilization/release-review/codegen/build.execve)

## 남은 릴리스 조건

실용 Rust 비교는 누락 키·오류 payload, 삭제·재삽입·순회 갱신, 중복 키·함수 반환, 압축이 CPU 기준에 미달한다. 다수 딕셔너리 동시 생존은 미확정이다. 동일 저장소 비교에서는 공유 값 조회 후 보존과 압축이 미확정이다. V167 상대 CPU 미확정 두 건을 포함해 모아 본 판정은 보류다. [최종 집계와 개별 판정 JSON](../../target/native-v168/packed-stabilization/release-review/release-evidence.json)
