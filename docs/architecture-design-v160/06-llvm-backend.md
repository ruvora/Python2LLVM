# 06. LLVM 백엔드와 ELF 파이프라인

**상태: R03·R07 반영, 도구체인 독립 실험 통과, 재리뷰 대기.** 최초 제품 타깃은 Linux x86-64 GNU다. Python 의미·물리 표현 선택은 MIR 단계에서 끝난다. LLVM 백엔드는 봉인된 `VerifiedMir`만 내린다.

## 연동 대안

| 방식 | 장점 | 위험과 용도 |
| --- | --- | --- |
| 텍스트 `.ll` + `llvm-as`/`opt`/`llc` | 러스트 의존성 없이 IR 및 실행 파일의 첫 경로를 검증할 수 있다. 중간 입력과 실패 출력의 경계가 명확하다. | 텍스트 생성·파싱과 별도 도구 호출이 추가된다. 동일 배포판의 도구 메이저를 맞춰야 한다. 최초 종단 검증과 독립 진단 도구로 적합하다. |
| `llvm-sys` + 작은 Rust 안전 래퍼 | C API로 모듈, 타입, 블록, verifier, new pass manager, 타깃 오브젝트를 제어한다. | V160 제품 경로로 선정한다. 작은 래퍼에서 `unsafe`와 버전·메시지·자원 관리를 제한한다. |
| Inkwell | Rust 타입과 라이프타임으로 일부 LLVM 자원 관리를 표현하고 builder 작업을 간결하게 만들 수 있다. | 필요한 new pass manager 및 타깃 API의 노출, 오류와 LLVM 버전 기능 호환성을 확인해야 한다. 간단한 빌드가 C API 래퍼보다 유지하기 쉽다는 근거가 확보되면 선택할 수 있다. |
| 자체 FFI 또는 C++ shim | 원하는 API를 직접 제어하고 외부 crate 수를 줄일 수 있다. | 포인터·버전·배포 계약의 유지 책임이 높고 C++ 링크 의존성이 늘 수 있다. 고유한 필수 API가 확인될 때 제한적으로 사용한다. |

제품의 MIR→LLVM 변환은 **`llvm-sys` C API 한 경로**로 구현한다. 텍스트 도구는 수기 실험과 제품 모듈의 검증·덤프 재현용이다. 제품 `.ll`은 같은 C API 모듈의 출력이다. 선택 이유는 필요한 API 범위와 독립 실험의 성공, 제한된 버전·자원 관리다. 동일 LLVM 모듈, 타깃과 최적화 패스의 경우 Rust 바인딩 선택 자체를 실행 성능 우위의 근거로 삼지 않는다.

## V160 도구체인 기준

| 항목 | 리뷰 제출안에서 고정한 기준 |
| --- | --- |
| 최초 빌드·실행 | Debian 12 Bookworm, `linux/amd64`. 검증 베이스 `rust@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85` |
| LLVM | 19.1.7. Debian `llvm-19`, `llvm-19-dev`, `libllvm19` 모두 `1:19.1.7-3~deb12u1`. 도구와 C API를 같은 패키지 배치에서 사용한다. |
| Rust 바인딩 | `llvm-sys = 191.1.2` 정확 버전, `force-dynamic`과 `strict-versioning`, `LLVM_SYS_191_PREFIX=/usr/lib/llvm-19`. 신규 CLI는 `libLLVM.so.19.1`에 링크한다. |
| 신규 CLI 사전 빌드 | 독립 프로브에서 Rust stable 1.100.1을 사용했다. 신규 CLI도 이 버전을 초기 기준으로 하고 공유 프런트엔드 의존성이 이 범위에서 빌드되는지 S1에서 확인한다. 실제 V159 런타임 아카이브에는 기존 호환 빌드 툴체인을 따로 적용한다. |
| 코드 생성 | triple `x86_64-unknown-linux-gnu`, CPU `x86-64` 기본, 추가 ISA 기능 없음, PIC, 기본 code model. 기준 릴리스 `default<O2>` 및 TargetMachine `LLVMCodeGenLevelDefault`. O0은 진단용이고 O3·LTO·`native` CPU는 기준선 밖이다. |
| C 링크 및 배포 | GCC 12.2.0 C 드라이버 `cc`, GNU binutils/ld 2.40, glibc/CRT 2.36 (`libc6`, `libc6-dev` 빌드 기록 `2.36-9+deb12u14`). `cc -pie -Wl,--fatal-warnings`로 기본 PIE를 생성한다. 기준 배포는 해당 Linux 환경으로 제한한다. |

릴리스 lock에는 베이스 이미지 digest, LLVM·CRT 패키지의 설치 출처·버전·해시, 전이 패키지 목록, `Cargo.lock`, target/CPU·pass·링커 플래그를 보관한다. 독립 실험은 정확한 LLVM 패키지와 바인딩을 설치·실행했다. 제품 sdist/패키징, 고정 apt 스냅샷 또는 검증 가능한 `.deb` 미러, 신규 CLI의 러스트 툴체인 없는 설치 이미지는 S1/S2에서 재현해야 한다. 생성 앱에는 빌드용 LLVM이나 rustc를 설치하지 않는다. 브리지 아카이브는 별도 배포 입력이다.

## 결정 가능한 타깃 초기화

1. `TargetSpec`으로 위 표의 triple·CPU·기능·relocation을 기록하고 ABI와 sysroot를 대조한다. 검증되지 않은 OS·CRT 또는 다른 하드웨어 조합은 추가 제품 타깃으로 승인하지 않는다.
2. LLVM TargetMachine의 데이터 배치를 모듈에 기록하고 같은 배치를 MIR 필드 크기와 정렬 계산에 사용한다. 호스트 포인터 폭이나 문자열로 하드코딩한 레이아웃을 타깃 근거로 사용하지 않는다. 지원하지 않는 타깃은 초기 진단으로 거절한다.
3. LLVM C API 후보는 `LLVMVerifyModule`, `LLVMRunPasses`, `LLVMTargetMachineEmitToFile`이다. 타깃 초기화, LLVM 메시지의 소유권, C API가 반환한 오류의 해제를 하나의 래퍼에 둔다. 컨텍스트·모듈·builder의 드롭 순서와 서로 다른 모듈 간 LLVM 값 혼입을 테스트한다.

## MIR 규칙과 LLVM 출력

| MIR | LLVM 대응 | 확인할 조건 |
| --- | --- | --- |
| `I64`, `F64`, Bool, unit | `i64`, `double`, `i1` 및 반환 unit. Bool의 메모리 표현은 `i8` | `i1`과 ABI `i8` 사이에서 `zext`/정규화를 적용한다. |
| 블록 인자와 edge | 기본 블록 생성, `br`, predecessor당 PHI 인자 | escaping 정의와 오류값은 적법한 우세·엣지를 가져야 한다. 결과 정의를 먼저 만든 뒤 PHI incoming을 채울 수 있다. |
| 스택 place, tuple, record | `alloca`, `load`, `store`, `extractvalue`, `insertvalue`, 필드 `getelementptr` | 출처, 크기, 초기화와 실제 필드 alignment가 검증된다. opaque `ptr`의 원소 타입은 연산에 명시한다. |
| checked int | `llvm.sadd/ssub/smul.with.overflow.i64`, 상태 비교, 성공·오류 분기 | LLVM UB가 생기기 전에 오류가 분기된다. `sdiv`/`srem`는 분모 0과 `MIN/-1` 가드 이후에만 실행한다. |
| float | 일반 `fadd`, `fmul`, `fdiv`, `fcmp` | Python 0 나눗셈의 검사, `NaN` 비교와 부호 있는 0을 보존한다. 임의 fast-math 속성을 붙이지 않는다. |
| 내부 정적 호출 | 전용 함수 심볼에 `call`, 결과 상태 분기 | calling convention, 선언과 정의의 signature, 상태 오류 경로가 일치한다. |
| C ABI | 버전 지정 외부 심볼, 고정 폭 스칼라, `ptr` out slot | 출처가 있는 외부 심볼만 선언한다. Rust 런타임 내부 이름을 호출하지 않는다. |

내부 오류는 상태 반환과 명시적 CFG로 전파한다. LLVM verifier는 구조 검증이며 산술·메모리 안전의 사전 조건은 `03`에서 확보한다. LLVM Lowering은 `sdiv`·`srem`를 0과 `(MIN,-1)`을 배제하는 성공 블록 안에서 생성한다. `select`는 이미 계산된 위험한 연산의 UB를 가려 주는 수단으로 쓰지 않는다. `nsw`/`nuw`, `inbounds`, `noalias`, `noundef`, lifetime, `noreturn` 등의 속성에는 `VerifiedMir`에 검증된 근거가 있어야 한다. 잘못된 MIR에서 근거가 없으면 lowering을 실패시키며 LLVM 검증에 맡기지 않는다.

## 최적화와 기계어 생성 순서

```text
Verified MIR → raw LLVM module → LLVM verify
   → O0 또는 고정 버전 O2 패스 → LLVM verify
   → optimized .ll / assembly / ELF .o
   → 기록된 외부 심볼 확인 → C 드라이버 링크 → ELF 검사 → 실행 테스트
```

- O0은 비교 및 진단용이며 LLVM 검증을 동일하게 실행한다. O2의 첫 정책은 고정 LLVM 배포의 `default<O2>`다. `sroa`/`mem2reg`, 인라이닝과 루프 패스 효과가 실제 기계어에 어떻게 반영되는지 확인한다. O3, LTO, vectorize 옵션과 타깃 CPU 특수화는 각각 별도 비교 대상으로 둔다.
- 보조 검증에는 같은 배포의 `llvm-as`, `opt -passes=verify`, `opt -passes=default<O2> -verify-each`, `llc -filetype=obj`를 사용한다. 제품은 같은 C API 백엔드에서 검증, 최적화 및 TargetMachine 출력을 수행한다. 도구별 진단과 버전은 별개 증거로 보관한다.
- Linux 링크는 `cc` 등 C 드라이버로 CRT와 sysroot를 해결한다. 입력은 생성 오브젝트와 승인된 플랫폼 라이브러리, 필요 시 **사전 빌드된 C ABI용 `.a`**다. `.rlib`의 Rust 메타데이터나 런타임 crate의 내부 Rust 심볼을 직접 링크 계약으로 쓰지 않는다. 런타임 없이 가능한 프로그램에서는 해당 아카이브를 링크 입력에서 제외한다.
- `--emit=hir,mir,llvm-ir,opt-llvm-ir,asm,obj,exe`를 설계 후보로 둔다. 생성물이 여러 개면 경로와 toolchain, `RuntimeRequirement`, 빌드 결과, 사용한 외부 함수의 목록·해시를 영수증에 기록한다. 생성·검증·링크 성공 후에만 임시 파일을 최종 출력 위치에 게시한다. 실패 시 이전 실행 파일은 새 빌드로 간주하지 않는다.
- ELF의 `.text`, `.rodata`, 재배치, 예외, 디버그 섹션을 분리하여 확인한다. 사용되는 함수 인스턴스만 만들고 실패 경로를 안전하게 합친다. 과도한 inlining을 기본으로 강제하지 않는다. 링커의 죽은 코드 제거를 이용하더라도 생성 단계의 무제한 variation을 허용하지 않는다.

## 독립 실험과 남은 제품 게이트

`target/architecture-design-v160/llvm-probe/`의 `pure.ll`은 런타임 입력 `argc`를 쓰는 PHI 루프다. `abi.ll`은 별도로 사전 컴파일한 Rust 정적 아카이브를 C ABI로 호출한다. Windows에 설치된 `llvm-as` 23.1.6으로 검증하고 Clang 23.1.7로 Linux ELF 오브젝트·어셈블리를 생성했다. Linux 컨테이너에서 `PATH=/usr/bin:/bin`으로 설정해 `rustc`를 찾을 수 없는 상태에서 C 링크와 실행을 확인했다. PIE의 기록된 동적 라이브러리는 `libc.so.6`였으며, PHI가 잘못된 시험은 검증에 실패했다. 정적 아카이브의 사전 빌드는 별도 단계에서만 Rust 컴파일러를 사용했다.

R07 재검증에서는 **같은 Linux 컨테이너**에 LLVM 19.1.7과 `llvm-sys` 191.1.2를 설치했다. 동적 `libLLVM.so.19.1`을 쓰는 독립 프로브가 수기 IR을 parse → verifier → O2 → verifier → ELF 오브젝트로 처리했다. `rustc`가 없는 PATH에서 링크한 PIE는 예상 상태 3으로 종료했고 `libc.so.6`만 `NEEDED`로 기록했다. 잘못된 PHI는 O2 전에 거절됐고 해당 오브젝트가 생성되지 않았다. 증거는 `target/architecture-design-v160/review-llvm19/probe.log`, `probe.elf.readelf.txt`, `probe-compiler.ldd.txt`, `Cargo.lock`에 있다. 제품의 Python Lowering·배포·실제 호환 아카이브·UB 반례 검증은 별도 게이트다.

기술 참고는 LLVM 공식 `Language Reference Manual`, `Opaque Pointers`, `opt` 및 `llc` 명령 가이드, `LLVM-C`의 Analysis·TargetMachine·PassBuilder API, `llvm-sys`와 Inkwell 패키지 문서다. C ABI의 호출 규약은 x86-64 System V psABI로 대조한다.
