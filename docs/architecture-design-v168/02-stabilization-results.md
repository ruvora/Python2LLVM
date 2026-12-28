# V168 R168-S01~05 안정화 검증

V168의 정량 릴리스는 보류 상태다. 공식 개발 기준선은 V167이다. 검증 후보의 SHA-256은 `d3598475e0c2d6a0644c92a3aa0bd05c32f0aa61a107f7693b966d5122df7c61`이다. 초기 9쌍 원자료와 안정화 과정의 선행 15쌍 원자료를 별도로 보존했다. [개발 후보 체크섬](../../target/native-v168/stabilization/refined/compiler.sha256) · [초기 검증](01-implementation-evidence.md)

## R168-S01 물리 표현

배치 실험의 요소 수와 예약 용량은 각각 1,048,576이었다. 따라서 64B와 48B 행의 배열 본문은 각각 64MiB와 48MiB다. 정확히 1,000,000행이라면 각각 61.04MiB와 45.78MiB다. 32B·40B 행과 분리 배열의 기존 실험은 배열 접근만 비교했다. [슬롯·배치 실험](../../target/native-v168/layout-probe/results.json)

동일한 제품 C 테이블의 실험용 복제본에서 Wide40과 범위가 검증된 Packed24 코덱을 비교했다. 7쌍, 키 131,072개, 엔트리 용량 131,072개, 버킷 용량 262,144개로 고정했다. 각 경우 행 할당은 17회였으며 Packed24의 누적 행 이동량은 12,582,656B에서 9,436,992B로 감소했다. [실제 C 테이블 원자료](../../target/native-v168/stabilization/layout-table/results.json)

| 값 저장 방식 | 키 탐색과 값 접근 CPU, Wide40 / Packed24 | 성장 CPU, Wide40 / Packed24 | 최대 RSS 중앙값, Wide40 / Packed24 |
| --- | ---: | ---: | ---: |
| 정적 값 | 76.96 / 73.80ms | 29.67 / 26.82ms | 20,348 / 17,400KiB |
| 개별 소유 값 | 69.90 / 73.27ms | 39.18 / 35.66ms | 28,540 / 25,464KiB |
| 공유 값 | 67.54 / 70.36ms | 29.95 / 29.30ms | 20,472 / 17,400KiB |

생성된 V168 객체 파일에 Wide40·Packed24 C 저장소를 각각 연결해 직접 행 주소를 사용하지 않는 두 워크로드를 7쌍씩 다시 실행했다. 실용 Rust 대비 작은 범위의 RSS 중앙값은 127.60%에서 116.00%, 동시 생존에서는 119.51%에서 102.40%로 내려갔다. 동시 생존의 CPU 효율 중앙값은 81.97%에서 100.18%가 됐다. 작은 범위의 CPU 중앙값은 Packed24에서도 69.20%였다. [제품 코드와 Packed24 교차 연결 탐색 실험](../../target/native-v168/stabilization/packed-product-replay/results.json)

GNU `size`의 테이블 목적 파일 `text` 항목은 Wide40 11,561B, Packed24 11,680B였다. 제품 후보는 키 24B와 Wide40을 합친 고정 64B 행을 유지한다. Packed24의 다음 제품 검증에는 컴파일러의 값 범위 증명, 직접 행 접근을 포함한 코드 생성, 실패·정리 경로 및 전체 회귀를 포함한다. Range16, Static8·Whole8과 분리 배열의 제품 검증은 남아 있다.

## R168-S02 생성 코드와 요소 계측

같은 키와 딕셔너리가 증명된 자기 대입은 우변 조회와 누락 키 검사를 보존하고 슬롯 쓰기를 제거했다. 순회의 현재 행에서 참조형 값을 읽도록 VerifiedMir에 행 근거를 연결했다. 해당 행의 조회와 갱신은 키를 다시 해시하지 않는다. 기존 키 갱신은 새 값을 준비하는 경로로 직접 들어가며 키의 재할당과 복사를 피한다. [IR·어셈블리 점검](../../target/native-v168/stabilization/refined/codegen/results.json)

검증 예제의 포함 검사에는 값 로드가 없었다. 대여 조회는 정적 키 해시 경로를 사용했고 정상 경로의 소유권 획득·정리는 0회였다. 키 오류 진단 경로에는 빈 토큰을 전달하는 정리 호출 1개가 남아 있다.

| 실제 생성 앱 계측, 각 64회 | 키 이동 | 값 이동 | 키 복사 | 값 슬롯용 본문 복사 | retain / release |
| --- | ---: | ---: | ---: | ---: | ---: |
| 정적 키·값 | 0 | 0 | 0B | 0B | 0 / 0 |
| 개별 소유 키·값 | 64 | 64 | 0B | 0B | 0 / 0 |
| 공유 값 | 0 | 64 | 0B | 0B | 128 / 192 |
| 작은 범위 | 64 | 0 | 0B | 128B | 0 / 64 |

공유 값 경로는 retain 128건과 이전된 최초 소유권 64건에 대응하는 release 192건을 기록했다. 작은 범위는 8,196B 원본에서 2B씩 총 128B를 독립 복사했다. 모든 계측 앱의 종료 시 보유 할당은 0개였다. 행 재배치 비용은 위 표의 문자열 본문 복사와 별도로 기록했다. [요소·할당 계측](../../target/native-v168/stabilization/refined/trace/results.json)

## R168-S03 신규 개별 정량 판정

13개 워크로드에 각각 15쌍을 적용했다. 긴 정적 키 조회는 최초 최소 시간 미달 표본을 보존하고 같은 입력을 16회씩 묶은 별도 측정으로 판정했다. 삭제·재삽입과 순회 중 갱신은 현재 행 조회 최적화 후 다시 측정했다. 기존 측정의 실행 ELF는 후보로 재생성한 ELF 및 오류 호출 래퍼 입력과 대조했다. 교차 표현은 별도 프로그램에서 1바이트 고정 폭 키를 저장하고 UTF-8 슬라이스로 조회하는 경로를 IR에서 확인해 측정했다. 두 C 저장소 실행 모두 정적 해시 경로를 사용했다. 일반 정적 키 워크로드는 해시 조회를 사용하므로 전용 고정 필드 표현의 성능으로 해석하지 않는다. [워크로드·표본 및 체크섬](../../target/native-v168/stabilization/refined/measurement-bindings.json) · [재측정](../../target/native-v168/stabilization/refined/confirm/results.json) · [교차 표현](../../target/native-v168/stabilization/refined/cross-aligned/results.json)

| 워크로드 | IndexMap CPU 효율 하한 | 동일 C 저장소 CPU 효율 하한 | IndexMap RSS 상한 | 동일 C 저장소 RSS 상한 |
| --- | ---: | ---: | ---: | ---: |
| 대여 조회 | 121.54% | 97.00% | 76.59% | 79.18% |
| 동적 소유 키·값 성장 | 90.60% | 90.26% | 98.96% | 99.05% |
| 긴 정적 키와 동일 범위 슬라이스 | 324.77% | 2,892.53% | 74.63% | 75.75% |
| 1바이트 고정 폭 키와 UTF-8 조회 | **23.81% 미달** | 111.92% | 76.45% | 76.24% |
| 고정 키 | 167.64% | 120.09% | 75.37% | 77.90% |
| 자기 대입 | 197.92% | 112.80% | 74.36% | 75.55% |
| 삭제·재삽입과 순회 중 갱신 | **35.13% 미달** | 126.04% | 73.96% | 75.91% |
| 중복 키·딕셔너리 및 요소 반환 | **72.20% 미달** | 105.07% | 75.42% | 77.49% |
| 공유와 조회 후 보존 | 101.06% | **87.38% 미확정** | 76.63% | 77.25% |
| 여러 딕셔너리 동시 생존 | **81.21% 미달** | 97.14% | 119.52% | 99.10% |
| 큰 원본의 작은 범위 저장 | **65.10% 미달** | **85.19% 미확정** | **127.58% 미달** | 98.39% |
| 압축 | **64.84% 미달** | **86.34% 미확정** | 77.43% | 77.14% |
| 누락 키 및 오류 페이로드 | **43.73% 미달** | 93.27% | 84.05% | 83.52% |

IndexMap 대비 CPU 6/13과 RSS 12/13, 동일 저장소 대비 CPU 10/13과 RSS 13/13이 통과했다. 긴 키 결과에는 같은 정적 문자열을 반복 조회할 때의 최적화가 포함된다. 누락 키는 동일한 오류 정보의 생성·소비를 측정했고, 진단 출력은 따로 확인했다. 현재 행 직접 조회를 적용한 뒤 삭제·재삽입과 순회 갱신의 CPU 하한은 동일 저장소 대비 49.49%에서 126.04%, IndexMap 대비 13.51%에서 35.13%로 상승했다.

## R168-S04 V167 상대 회귀

V167 승인 ELF 90개를 최종 검증 후보에서 바이트 단위로 재현했다. 대표 두 워크로드의 A/A CPU 비율 신뢰구간 상한은 문자열 리스트 개별 소유 103.27%, 긴 문자열 키 조회 102.72%로 5%의 측정 분해능을 확인했다. 원래 V167 승인 표본에서 CPU를 독립 호출로 판정한 `pop`과 슬라이스는 이번 CPU 회귀에서도 독립 호출 ELF를 사용한다. [A/A 원자료](../../target/native-v168/stabilization/relative-aa/results.json) · [A/B 원자료](../../target/native-v168/stabilization/relative-ab/results.json) · [최종 후보 ELF 확인](../../target/native-v168/stabilization/refined/elf-audit/results.json)

이전 미확정 두 항목의 A/B CPU 시간 비율 상한은 리스트 개별 소유 101.25%, 긴 문자열 키 조회 100.61%로 각각 통과했다. 초기 A/B에서 미확정인 CPU 항목 16건에는 확인 표본을 한 번 추가했다. 유효한 동일 입력 표본은 합산했고, 최소 실행 시간을 충족하지 못해 입력을 확대한 경우에는 해당 표본을 따로 판정했다. 전체 상대 회귀는 CPU 86/86, RSS 87/87 통과했다. 개별 CPU 상한의 최댓값은 104.97%, RSS 상한의 최댓값은 109.14%였다. [확인 측정 프로토콜](../../target/native-v168/stabilization/relative-confirmation/protocol.json) · [확인 표본](../../target/native-v168/stabilization/relative-confirmation/results.json) · [최종 집계](../../target/native-v168/stabilization/stabilization-evidence.json)

## R168-S05 안전성 및 Linux 호환성

- 최종 후보에서 단위·MIR 46건, CPython 3.14.8 차등·sanitizer 실행 60회, 진단 3건과 실패 주입을 검증했다. [단위·MIR](../../target/native-v168/stabilization/refined/unit.log) · [차등 검증](../../target/native-v168/stabilization/refined/contracts-plus/contracts.json) · [실패 주입](../../target/native-v168/stabilization/refined/storage.log)
- Linux에서 기존 11개 V159 테스트 모음을 오프라인으로 재빌드해 234건을 통과했다. Linux에서 추가로 실행된 6건을 포함한다. 기존 FastAPI 이미지에서 TCP 응답 8건의 상태 코드·본문 길이·SHA-256과 앱 ELF 체크섬이 승인 기록과 일치했다. [Linux V159 로그](../../target/native-v168/stabilization/linux-v159.log) · [FastAPI TCP](../../target/native-v168/stabilization/v159-fastapi/result.json)
- 보호 파일 1,330개의 SHA-256을 대조했고 차이는 0개였다. 생성 앱 빌드에서 `rustc` 호출과 Rust 파일 생성이 0회였으며 신규 경로에 호환 브리지 기호가 연결되지 않았다. [보호 파일](../../target/native-v168/stabilization/protected-files.json) · [앱 빌드 추적](../../target/native-v168/stabilization/refined/codegen/build.log)

정량 재심사는 신규 CPU·RSS 개별 미달과 미확정을 해소하고 제품 표현 선택을 확정한 뒤 요청한다.
