# V171 구현 1단계 검증 기록

R171-A01~07을 상세 설계와 검증 계획에 반영하고, 레코드 참조 필드의 형식과 소유권 계획을 HIR·VerifiedMir에 연결했다. 공식 개발 기준선은 **V170 r6**이다. [상세 설계](00-native-record-reference-fields.md) · [검증 계획](01-verification-plan.md)

## 구현 범위

- HIR에서 앞서 선언된 정확한 레코드 클래스를 필드와 초기화 매개변수의 타입으로 해석한다. 초기화 값의 타입은 클래스 ID로 확인한다.
- VerifiedMir에서 클래스 간 참조 방향과 초기화 인자 타입, 필드별 단일 초기화를 재검증한다. 클래스별 필드 계획은 각 참조 슬롯에 독립적인 공유 의무를 선택하는 보수적 초기 계약을 사용한다.
- 클래스별 정리와 필드 수명 경로가 연결되기 전까지 복합 레코드 생성에는 `E1710 RecordFieldLifetimePending` 진단을 낸다. 합성 MIR이 참조 필드를 가진 레코드를 기존 실행 경로로 전달하는 경우도 검증기가 거절한다.

변경은 V171 작업 소스의 HIR와 VerifiedMir에 한정했다. 승인 보존본과 기준선은 V170 r6에 고정되어 있다. [HIR](../../../../crates/native/src/hir.rs) · [VerifiedMir](../../../../crates/native/src/mir/verify.rs) · [공식 기준선](../../dist/pyrustc-native-baseline.json)

## 검증 결과

| 항목 | 결과 |
| --- | --- |
| Linux x86-64 오프라인 Cargo 빌드 | V170 보존본의 잠긴 의존성, Rust 1.100.1 및 LLVM 19.1.7에서 성공 |
| 단위·MIR | **72/72** 통과, V170 기존 67건과 신규 5건 |
| 컴파일러 CLI | 참조 필드 선언을 포함한 기존 스칼라 레코드 프로그램 출력 17 확인. 복합 레코드 생성은 지정 진단을 반환하고 실행 파일을 게시하지 않음 |
| V170 대표 ELF 재생성 | `int-fixed`, `str-retained-return`, `str-delete-reinsert` **3/3** 바이트 일치. 승인 리뷰의 개별 해시와도 일치 |

검증 로그와 후보 빌드는 `target/native-v171/phase1/`에 있다. 개발 컴파일러 SHA-256은 `3adf64f3bd689af912a5f0ecbfa4d8b540907569d8e4289a94e6e47496eb4319`이다.

이 단계의 검증 범위는 정확한 클래스 타입·DAG·필드별 공유 계획과 기존 실행 경로 보호다. 지역 필드 연산과 클래스별 정리, 독립 반환 및 컨테이너 연결, 전체 의미론·sanitizer 및 정량 실측은 이후 단계의 검증 범위다.
