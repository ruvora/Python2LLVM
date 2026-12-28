# V159 생성 코드와 기계어

## 동일 소스 계열의 정적 크기 비교

Windows x86-64 GNU Release, `-O`, 고정 키 응답 투영 20만 회 워크로드. 세 pyrustc 모드는 동일 계산을 사용한다. 호환·혼합의 계수는 `sys.argv`에서, 타입은 표준 입력에서 받고, Rust 참조 구현은 표준 입력과 `black_box`를 사용한다. Python AST 식 수는 호환·혼합 입력 전체 102개다. 타입 실행기 드라이버가 달라 Python AST 식 비율의 정확한 분모로 호환 경로의 102개를 적용하지 않았다.

| 실행 방식 | 생성 Rust AST 식 | MIR 기본 블록 | 최적화 LLVM IR 크기 | 실행 파일 바이트 |
| --- | ---: | ---: | ---: | ---: |
| 호환 | 4,153 | 3,332 | 3,010,879 B | 20,058,624 B |
| 혼합 | 4,622 | 3,513 | 3,079,744 B | 20,063,232 B |
| 타입 | 3,249 | 2,560 | 6,074,296 B | 6,010,880 B |
| 직접 Rust | — | — | 66,661 B | 5,005,892 B |

근거는 `target/architecture-review-v159/windows-verified/results.json`과 `06-fixed-map/`의 `.mir`, `.ll`, `*-disassembly.txt`, `*-sections.txt`다. Rust AST는 `PYRUSTC_TRACE_AST_SIZE=1`이 주입 직전에 센 결과다. MIR 블록 수에는 도우미와 예외 정리 블록도 포함되며 동적으로 실행된 블록 수와 구분한다. LLVM IR 텍스트 바이트에는 심볼, 메타데이터와 인라이닝 효과가 포함된다.

## 실제 생성물에서 확인한 동작

| 경로 | 생성 Rust AST와 MIR/LLVM 근거 | 기계어상 의미 |
| --- | --- | --- |
| 호환 | 타입 정보와 무관하게 Python `Value`, 바인딩 및 런타임 객체 호출을 생성한다. 동일 계산에서 혼합의 레코드 probe 심볼은 호환 바이너리에 없다. | 반복 경로에 객체 조회, 예외 전파, 참조 관리와 간접 호출이 들어간다. |
| 혼합 | `mixed.ll`의 `compat_record_loop_probe_0_539`에서 `source_exact_i64_slot` 후 진입하고 루프에는 i64 `phi`와 반복 종료 분기가 남아 있다. | `mixed-disassembly.txt`의 해당 probe에 정적 명령어 약 163개, 호출 명령 8개, 점프 14개 및 `subq $0x2d0, %rsp`가 보인다. 함수 전체 수치이며 루프 한 번당 호출 또는 스택 최대치로 읽을 수 없다. |
| 타입 | `typed.mir:3942`에는 `Dict<String, i64>::from_scalar_literal`, `typed.mir:4565`와 `typed.mir:8540`에는 `graph_checked<Dict<...>>`가 남는다. `runtime/src/dict.rs:10`, `runtime/src/dict.rs:315`의 일반 맵은 `Arc<Mutex<_>>`와 `IndexMap`을 보유한다. | 스칼라 인자 타입을 알아도 호출마다 반환 딕셔너리의 Rust 저장소가 구체화된다. 혼합에서는 해당 구조를 루프 내부에서 일시적인 필드 묶음으로 쓴다. |
| 직접 Rust | `rust.ll`과 `rust.s`에서 입력을 사용하는 계산 루프와 결과 사용이 남아 있다. 결과를 관찰하는 데 필요한 단순 `Reply` 구조 표현을 사용한다. | 루프에서 Python 객체, 동적 속성, 범용 맵을 생성하지 않는 네이티브 목표 대조군이다. Rust가 Python API 전체를 구현한 비교는 아니다. |

MIR에서 반환 딕셔너리를 생성한다는 사실과 프로파일에서 반복당 호환 할당이 사라진 사실을 함께 보면, 고정 투영의 백엔드 격차는 코드가 어떤 표현을 반복 중 유지하느냐에 좌우된다. Rust 코드 생성 단계를 우회해 LLVM을 직접 사용해도 이미 호환 런타임 호출과 공유 맵으로 확정된 의미는 저절로 달라지지 않는다.

Linux에서는 기존 Rust AST 설치 지점에 pretty-printer만 추가한 진단용 컴파일러로 생성 Rust 텍스트를 덤프했다. 제품 코드는 수정하지 않았다. `target/architecture-review-v159/linux-verified/measure/06-fixed-map/mixed-generated.rs:1657`과 `typed-generated.rs:170`에서 동일한 표현 차이를 확인했다. 같은 폴더에 호환·혼합·타입의 Rust 텍스트, MIR, 최적화 LLVM IR 및 실제 ELF disassembly가 있다. 그 코드를 찍은 방법은 `target/architecture-review-v159/Dockerfile.linux-codegen`에 남았다.

Windows disassembly의 probe 스택 예약은 720 B다. 여기에 저장 레지스터, 호출된 함수, 다른 실행 경로의 스택은 포함되지 않는다. `SizeOfStackReserve`는 PE 예약 최대치다. FastAPI의 Linux `VmStk`와 같은 지표가 아니다. 어셈블리에 보이는 메모리 피연산자를 세는 것은 데이터 접근·캐시 미스의 동적 측정을 대체하지 않는다. 현재 표본에서 SIMD 적용 여부를 프로젝트 전체 특성으로 일반화할 수 없다.

Linux PMU로 검증한 고정 키 투영의 20만 회 증가분은 호환 372.29억 명령어와 약 68.05억 분기, 혼합 459만 명령어와 약 100만 분기, 타입 8.67억 명령어와 약 1.53억 분기, 직접 Rust 441만 명령어와 약 100만 분기였다. PMU는 시작 비용을 별도 0회 실행으로 차감한 값이다. 절대 시작 비용과 반복 증가분을 합치면 단발 실행의 격차가 다시 드러난다. 실측 조건과 원자료는 `06-performance-baseline.md`에 정리했다.

## FastAPI 실행 파일

V159 배포 이미지에서 추출한 `/app/app`은 697,257,968 B, 664.96 MiB다. `target/architecture-review-v159/fastapi-size.txt`와 `fastapi-readobj.txt`는 그 파일을 대상으로 직접 생성했다.

| 구성 | MiB |
| --- | ---: |
| 실행 코드 | 592.60 |
| 언와인드와 예외 테이블 | 39.21 |
| 디버그 섹션 | 4.05 |
| 데이터, 심볼, 재배치, 헤더 및 기타 | 29.11 |

실행 코드가 파일의 약 89%다. 제품 전체의 코드 팽창을 디버그 정보나 크레이트 분할로 설명하기 어렵다. 같은 파일의 동적 의존성은 glibc, `libgcc_s`, `libm`, 로더다. 목록은 `target/architecture-review-v159/fastapi-image-evidence/compat-server-dependencies.txt`에 있다. Windows의 작은 바이너리 대조에서도 비어 있는 호환 PE가 19,892,224 B, 타입이 5,612,032 B, 직접 Rust가 5,003,314 B다. 타입 컴파일러가 런타임 라이브러리를 링크 입력으로 전달하므로 빈 실행 파일의 크기만으로 모든 타입 프로그램이 어떤 초기화 함수도 사용하지 않는다고 판단할 수 없다.

## 빌드 시간에 대한 판단

아키텍처 영향은 LLVM보다 앞에서 확인된다. 혼합은 호환 본문과 검증된 변형을 함께 내보내 일부 샘플의 MIR 블록 수가 오히려 증가한다. 호환의 예외 전파, cleanup 및 공통 도우미가 얼마나 중복 생성되는지는 함수별 수와 최종 심볼 비용을 연결해야 한다. 동일 FastAPI의 호환 대조용 이미지 빌드 시간은 `target/architecture-review-v159/compat-docker-build.log`에 단계별로 기록했다. 기존 V152 분할 변경 수치와 깨끗한 콜드 빌드 비교로 합치지 않는다.
