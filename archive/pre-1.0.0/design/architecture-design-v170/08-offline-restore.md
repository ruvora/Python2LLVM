# V170 r6 공식 릴리스 보존 및 오프라인 복원

R170-R01~04를 완료하고 **V170 r6을 공식 Linux x86-64 개발 기준선으로 확정했다.** 승인된 제품 소스와 컴파일러를 고정했다. [공식 기준선](../../dist/pyrustc-native-baseline.json)

## 승인 후보와 보존본

| 항목 | 값 |
| --- | --- |
| 공식 릴리스 | V170 r6 |
| 컴파일러 내부 버전 | `0.167.0` |
| 배포 보존본 | `dist/pyrustc-v170-linux-x86_64.tar.gz` |
| 크기 | 291,308,355바이트 |
| 보존본 SHA-256 | `75255be5ef558a9a5a33a6cd32f63980e43eb195bbb365ae9f64d5957ac886e1` |
| 승인 컴파일러 SHA-256 | `7e6af1db10307c251c199faad833bfbe54d552e3a0039d086161a8c4a147a5d0` |
| 승인 리뷰 ZIP SHA-256 | `f8fc0b5ac7ec4ae1994bbc5edbf338481ac9d26f9ae775afb346843e8ea16670` |

보존본에는 승인 소스와 잠긴 Cargo 의존성, 승인 컴파일러와 V159 브리지, 신규 제품 ELF 28종과 Rust 대조군 ELF 56종, 기존 승인 ELF 123종을 담았다. 각 워크로드의 생성 HIR·MIR·LLVM IR·어셈블리, 최종 및 이전 미달·미확정·중단 표본, 재계산 검증기와 안전성·호환성 기록을 함께 보존했다. [보존본](../../dist/pyrustc-v170-linux-x86_64.tar.gz) · [SHA-256](../../dist/pyrustc-v170-linux-x86_64.tar.gz.sha256)

## 승인된 정량 결과

| 게이트 | 통과 | 가장 불리한 95% 신뢰구간 경계 | 기준 |
| --- | ---: | ---: | ---: |
| 신규 실용 Rust CPU | 28/28 | 90.48% | ≥ 90% |
| 신규 동일 C 저장소 Rust CPU | 28/28 | 95.91% | ≥ 90% |
| 신규 최대 RSS | 56/56 | 98.14% | ≤ 120% |
| V169 상대 CPU | 115/115 | 104.987% | ≤ 105% |
| V169 상대 RSS | 116/116 | 108.48% | ≤ 110% |

`int-growth-compact`의 실용 Rust CPU 하한은 90.48%, `str-repeated-share`의 동일 저장소 Rust CPU 하한은 95.91%, `final-long/long-sequential`의 V169 상대 CPU 상한은 104.987%다. 승인 성능 기준은 보존된 계측 ELF와 연결된 원표본이다.

## 독립 오프라인 복원

네트워크를 차단한 새 Linux x86-64 컨테이너에서 Rust 1.100.1, LLVM 19.1.7, GCC 12.2.0으로 복원했다. 배포 폴더는 읽기 전용으로 연결했고, 빈 Cargo 작업 디렉터리에서 보존 의존성과 잠금 파일로 재빌드했다. [격리 기록](../../dist/pyrustc-v170-linux-x86_64.isolation.json)

| 항목 | 결과 |
| --- | --- |
| 외부 보존본 및 내부 파일 무결성 | 외부 SHA-256 일치, 내부 3,342/3,342 검증 |
| 최종 리뷰 증거 | 내부 588/588 검증, 저장 CPU·RSS 판정 재계산 일치 |
| 컴파일러·브리지 재빌드 | 모두 성공, 단위·MIR 67/67 및 브리지 단위 3/3 통과 |
| 신규 실행 동등성 | 28/28, 각 세 입력에서 보존 ELF·복원 ELF·두 Rust 대조군 출력 일치 |
| 기존 ELF와 대표 실행 | 123/123 해시 일치, 대표 10/10의 복원 출력 일치 |
| V159 ABI | ABI 버전 1, 컴파일러와 브리지 네 조합의 i64 왕복 16/16 |
| 안전성 | CPython 3.14.8 보존 출력 대조 및 sanitizer 124회, 진단 3건, 실패 주입 16/16 |

안전성 재실행에서 ASan·UBSan·LeakSanitizer를 활성화했다. 첫 복원에서 확인한 Windows 기준 출력의 CRLF는 Linux 비교 입력에서 LF로 정규화했다. 승인 원자료와 제품 코드를 그대로 보존한 최종 패키지로 전체 복원 절차를 다시 실행했다. [복원 JSON](../../dist/pyrustc-v170-linux-x86_64.restore.json) · [전체 로그](../../dist/pyrustc-v170-linux-x86_64.restore.log)

| 바이너리 | 승인 보존본 SHA-256 | 오프라인 재빌드 SHA-256 |
| --- | --- | --- |
| 컴파일러 | `7e6af1db10307c251c199faad833bfbe54d552e3a0039d086161a8c4a147a5d0` | `aabc3d383318965db9bb8213342ef0d062c45ae9e3c287d764c04d2fbc17f2e1` |
| V159 브리지 | `49eaff2d6aac3f686c99bef9ba1bdc7b363f9063f66b9aae3eb5c1bf6dfa4188` | `8dbbabf11b113e0f8f584c58a6c48ddccc5a34fdab40b3bb34495fe87cba68b7` |

복원된 바이너리는 위 실행 동등성과 ABI를 통과했다. 승인 성능 계측과 재계산에는 보존된 ELF와 원표본을 사용했다.

## 복원 재현

배포 폴더를 읽기 전용 `/dist`로 연결하고, `sha256:f15be38b43bc6447f171509a8112fd50b144519f5e9334f29a48e2fceab1930c` 이미지를 `--pull never --network none --platform linux/amd64`로 실행한다. 최초 실행 명령과 자원 제한은 격리 기록에 포함했다. [격리 기록](../../dist/pyrustc-v170-linux-x86_64.isolation.json)
