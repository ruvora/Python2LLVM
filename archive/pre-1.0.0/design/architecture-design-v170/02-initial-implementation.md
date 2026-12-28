# V170 레코드 참조 딕셔너리 초기 구현 및 검증

**R170-A01~06을 반영하고 초기 제품 경로를 연결했다.** V170의 정량 판정은 후속 검증 대상이다. 공식 개발 기준선은 **V169 r15**다. [상세 설계](00-native-record-reference-dictionaries.md) · [검증 계획](01-verification-plan.md)

## 연결한 제품 경로

`dict[int, Record]`와 `dict[str, Record]`는 정확한 레코드 클래스와 기존 키 타입을 사용한다. 조회·삽입·교체·삭제·키 순회, 딕셔너리와 레코드 반환 및 V169 리스트와의 공유를 연결했다. C 포인터 행과 LLVM 포인터 필드를 사용하며 초기 후보의 행 폭은 정수 키 16B, 문자열 키 32B다. 두 디스크립터는 64B이고 기존 공유 헤더를 포함하면 72B다. [정수 키 지원](../../../../crates/native/src/backend/dict_support.c) · [문자열 키 지원](../../../../crates/native/src/backend/strdict_support.c) · [LLVM 딕셔너리 생성](../../../../crates/native/src/backend/dicts.rs)

초기 경로는 레코드 딕셔너리에 참여하는 클래스를 공통 분석에서 공유로 선택한다. 리스트와 두 딕셔너리가 같은 레코드 주소와 카운터 계약을 사용한다. 간섭 없는 같은 블록의 필드 조회에는 대여를 사용한다. 독립 조회는 성공한 뒤 카운터와 정리 의무를 확보하며, 딕셔너리에 참여하는 클래스의 리스트 지역 교체에는 완전한 release를 적용한다. V169 전용 최적화의 승인 ELF는 바이트 일치로 대조했다. [공통 관리 모드](../../../../crates/native/src/mir/record_lists.rs) · [수명 검증](../../../../crates/native/src/mir/memory.rs)

멀티 저장소 성장과 압축은 모든 새 저장소를 먼저 준비한 뒤 일괄 게시한다. 준비 실패 시 기존 행의 위치와 의무를 보존하며 실제 획득한 새 값 의무만 정리한다. 문자열 키 추가 할당, 행과 버킷 준비 실패, 카운터 포화, 동일 레코드 교체를 C 테스트로 확인했다. [저장소 실패 주입](../../native/tests/record_dict_storage.c)

## 직접 검증 결과

| 검증 항목 | 결과 |
| --- | --- |
| Linux x86-64 컴파일러 단위·MIR | 60/60 |
| CPython 차등 및 sanitizer | 13개 프로그램의 O0·O2 및 계측 실행 52회, 지원 범위 진단 3건 |
| C 저장소 실패 주입 | 정수 키·문자열 키 캐시·문자열 키 무캐시 3/3, ASan·UBSan·LeakSanitizer |
| V159 브리지 i64 왕복 | 4/4 |
| V169가 보존한 이전 ELF 재생성 | 107/107 바이트 일치 |
| V169 신규 승인 ELF 재생성 | 16/16 바이트 일치. 마지막 `pop` 포함 |
| 선택적 연결 | 대표 3종에서 앱 빌드 중 rustc·Cargo 호출 및 호환 런타임 서비스 0회 |
| 해시 캐시 TLS | 정수 키와 짧은·동적 문자열 키 대표 실행 0B, 긴 정적 문자열 키 대표 실행 3,072B |

ELF 비교에는 실제 V169 공식 보존본의 체크섬과 최초 빌드 경로를 사용했다. 바이트 일치는 생성 코드 증거다. 신규 28종의 두 Rust 대조군 CPU·RSS와 V169 상대 CPU·RSS는 개별 정량 측정과 신뢰구간 판정이 남아 있다. 공유 수명 이외의 딕셔너리 슬롯 모드, 소유권 이동 경로의 RC 비용 및 실제 RSS는 후속 최적화와 검증의 대상이다.

## 초기 후보와 증거

- 초기 후보 SHA-256 `626a1ecc23e2fef7d495dd032fbf60617e6f1e64269e39b153abe443bd482970`
- 초기 증거 JSON SHA-256 `31c26f998da90397a7ce859c9ddbdca9e1f098dda123ff221e00da05fe0ca3c1`
- 후보와 로그는 `target/native-v170/initial/validated/`에 모았다. 증거 JSON이 실행별 판정·링크 추적·ELF 감사와 로그 체크섬을 연결한다. [후보 컴파일러](../../target/native-v170/initial/validated/pyrustc-native) · [초기 증거 JSON](../../target/native-v170/initial/validated/initial-evidence.json) · [ELF 감사 원본](../../target/native-v170/initial/validated/elf-audit/elf-audit.json)
