# V168 R168-S15~16 최종 안정화 보고서

R168-S15와 R168-S16의 새 측정이 모두 통과했다. 기존 승인 ELF 증거를 연결한 릴리스 집계는 신규 CPU·RSS 각 26/26, V167 상대 CPU 86/86 및 RSS 87/87이다. 압축의 독립 재측정은 실용 Rust CPU 미확정으로 기록했다. 공식 개발 기준선은 V167이다. V168 정량 릴리스의 최종 승인과 기준선 전환은 리뷰에서 판정한다.

## R168-S15. 삭제·재삽입과 순회 갱신

기존 두 Rust 대조군과 워크로드를 유지했다. 1,600,000회 입력은 533,334쌍의 삭제와 재삽입, 4,800,000건의 값 읽기·교체를 수행하고 마지막에 3개 키의 삽입 순서에 의존하는 체크섬을 소비한다. 실용 `IndexMap` 대조군은 `shift_remove`와 `values_mut`을 사용한다. 동일 C 저장소 Rust는 일반 삭제·삽입과 현재 행 순회·값 교체를 각각 ABI를 통해 호출한다. 모두 정적 키·값, 마지막으로 이동하는 재삽입 순서, 동일한 결과를 사용한다. 인접 문장 결합은 네이티브 컴파일러가 생성한 실행 파일에 적용된다. [대조군 소스](../../native/tests/reference_dict_release_control.rs) · [정식 원자료](../../target/native-v168/final-stabilization/release-review/new/results.json)

VerifiedMir에서 연속된 삭제와 삽입이 같은 딕셔너리 지역 변수 및 같은 정적 ASCII 키를 사용하고, 두 문장 사이에 부작용 없이 리터럴 값만 준비하는 경우를 찾는다. 실행 중 삭제 대상이 소유 토큰 없는 마지막 활성 행이면, 단일 탐색으로 그 버킷과 행을 재사용한다. 이미 끝에 있는 키를 삭제하고 다시 넣은 것과 순서가 같다. 다른 행, 소유 키나 값, 저장 범위를 증명할 수 없는 경우에는 기존 삭제 및 삽입을 수행한다. 누락 키는 첫 삭제 위치에서 원래 `KeyError`를 전달한다. 최적화는 기존 Packed24·Wide40 슬롯 규격과 KeyError ABI 안에서 동작한다.

순회에서는 VerifiedMir가 보장하는 활성 행과 이미 읽은 엔트리 배열 주소를 재사용한다. 도달 가능한 모든 참조형 딕셔너리 값 쓰기가 프로그램 수명의 값이라는 증명이 있을 때만 이전 값의 빈 소유 토큰 검사와 정리 호출을 제거한다. 동적 쓰기가 가능한 경우에는 기존 정리 계약을 적용한다.

| 독립 실험, 7쌍의 순 CPU 중앙값 | 이전 후보 | 이번 후보 |
| --- | ---: | ---: |
| 삭제·재삽입 반복 | 22.212ms | 7.334ms |
| 순회 중 값 길이 읽기·교체 | 8.587ms | 4.486ms |
| 삭제·재삽입과 순회 갱신 결합 | 42.442ms | 22.078ms |

각 행은 별도 프로그램의 측정값이며 합산하지 않는다. 독립 C 저장소 계측에서 각 단계 32,768회 기준 중앙값은 삭제 1.227ms, 재삽입 1.056ms, 희소 순회·교체 0.403ms였다. 결합 입력 16,000회에서 마지막 행을 **5,333회** 바로 재사용했고 버킷 탐색은 이전 계측 16,005회에서 5,339회로 줄었으며 엔트리 이동은 0B였다. 탐색 수는 프로세스별 SipHash 시드에 따라 달라진다. [독립 실험 표본](../../target/native-v168/final-stabilization/reinsert-phases/results.json) · [C 단계 표본 예시](../../target/native-v168/final-stabilization/release-review/stages/packed-1.csv) · [저장소 카운터](../../target/native-v168/final-stabilization/release-review/counters/results.json) · [생성 LLVM IR](../../target/native-v168/final-stabilization/release-review/new/delete-iterate-update.opt.ll)

정식 15쌍에서 삭제·재삽입·순회 갱신의 실용 Rust CPU 효율은 **124.67~148.87%**로 하한 90% 기준을 통과했다. 동일 C 저장소 Rust CPU 효율 하한은 **500.25%**이며 RSS 비율 상한은 실용 Rust **75.74%**, 동일 C 저장소 Rust **76.45%**다. 기존 후보의 실용 Rust CPU 구간 **79.21~86.12%**를 보존했다. [새 표본](../../target/native-v168/final-stabilization/release-review/new/results.json) · [이전 표본](../../target/native-v168/cpu-stabilization/release-review/new/results.json)

## R168-S16. `v165/dict-insert` 측정 분해능

기존 A/A의 CPU 시간 비율 상한 105.20%와 모든 원자료를 보존했다. 새 측정의 독립 그룹은 페어당 8회에서 12회, 페어 수는 16쌍에서 32쌍으로 높였다. CPU 3에 고정하고 표준 환경 변수만 전달했다. 기존 입력 1,000,000, 개별 순 CPU 하한 50ms, 시작 비용 차감, 대조군 순서 교차 및 기존 95% 판정 기준을 유지했다.

동일 ELF A/A 구간은 **98.34~103.30%**, V167 대비 A/B 구간은 **98.61~100.52%**로 각각 통과했다. 이전 `dict-large`의 A/B 상한 102.34%를 유지했다. V167 승인 ELF 90개는 이번 후보에서도 바이트가 일치했다. V167 상대 RSS 87종을 15쌍씩 재측정했고 최대 상한은 **109.66%**로 모두 통과했다. [S16 고정 프로토콜](../../target/native-v168/final-stabilization/insert-relative/protocol.json) · [S16 실행별 표본](../../target/native-v168/final-stabilization/insert-relative/results.json) · [RSS 87종 원자료](../../target/native-v168/final-stabilization/v167-rss/results.json) · [ELF 감사](../../target/native-v168/final-stabilization/release-review/elf-audit/results.json)

## 신규 13종과 기존 승인 연결

CPU는 효율의 95% 신뢰구간 하한, RSS는 비율의 95% 신뢰구간 상한이다. 개별 기준은 각각 90% 이상과 120% 이하다. [판정과 실행별 표본의 연결 JSON](../../target/native-v168/final-stabilization/release-review/release-evidence.json) · [계측 ELF 15건 검증](../../target/native-v168/final-stabilization/release-review/measurement-bindings.json)

| 워크로드 | 실용 Rust CPU | 실용 Rust RSS | 동일 저장소 CPU | 동일 저장소 RSS |
| --- | ---: | ---: | ---: | ---: |
| 대여 조회 | 110.08% | 76.24% | 127.86% | 77.78% |
| 동적 소유 키·값 삽입 및 성장 | 111.08% | 93.24% | 93.98% | 98.98% |
| 긴 문자열 조회 보완 | 862.22% | 71.83% | 1,279.57% | 75.78% |
| 고정 키 | 145.30% | 75.42% | 166.60% | 76.57% |
| 자기 대입 | 176.53% | 76.91% | 169.88% | 78.71% |
| 삭제·재삽입·순회 갱신 | 124.67% | 75.74% | 500.25% | 76.45% |
| 중복 키·함수 반환 | 103.59% | 78.16% | 160.96% | 77.96% |
| 공유 값 조회 후 보존 | 100.16% | 77.11% | 102.31% | 77.82% |
| 다수 딕셔너리 동시 생존 | 100.97% | 110.97% | 99.38% | 99.03% |
| 큰 원본의 작은 범위 저장 | 102.30% | 98.78% | 116.10% | 79.79% |
| 압축 | 92.70%¹ | 78.15% | 93.91% | 78.32% |
| 교차 표현 조회 | 145.87% | 77.07% | 280.52% | 77.54% |
| 누락 키·오류 payload | 339.43% | 82.51% | 634.10% | 81.78% |

¹ 새 압축 측정 30쌍의 실용 Rust CPU 구간 **84.39~93.38%**는 미확정이다. 이 측정만 집계하면 실용 Rust CPU 12/13이다. 이번 컴파일러로 기존 승인 측정과 같은 입력 소스를 다시 빌드한 압축 ELF는 바이트가 일치했고, 실용 Rust ELF의 체크섬도 일치했다. 기존 승인 30쌍의 하한 **92.70%**를 유지 증거로 연결했으며, 새 표본 및 판정은 증거 JSON에 함께 수록했다. 사전 구성 누락 키 보완 측정의 실용 Rust CPU 구간 **82.75~92.00%**도 미확정이다. 이 보완 실험과 정규 누락 키는 각각 보존한다. [기존 승인 증거](../../target/native-v168/cpu-stabilization/release-review/release-evidence.json) · [새 압축 확인 표본](../../target/native-v168/final-stabilization/release-review/confirmation/new/results.json) · [새 압축 통합 판정](../../target/native-v168/final-stabilization/release-review/confirmation/new/pooled.json) · [사전 구성 누락 키](../../target/native-v168/final-stabilization/release-review/error-prebuilt/results.json)

## 안전성, 호환성 및 후보 해시

- 단위·MIR 49건과 CPython 3.14.8 차등·sanitizer 80회, 진단 3건을 확인했다. 비말단 키의 순서 변경, 마지막 행 재사용, 소유 값의 정리, 누락 키의 최초 오류와 원래 키를 검증했다. Wide40·Packed24·복사 압축 비교 구성에서 ASan·UBSan·LeakSanitizer와 실패 주입을 통과했다. [차등 테스트](../../target/native-v168/final-stabilization/release-review/contracts/contracts.json) · [저장소 검사](../../target/native-v168/final-stabilization/release-review/storage.log)
- Linux V159 234건, 기존 FastAPI TCP 응답 8건과 ELF, 보호 파일 1,330개가 통과 또는 일치했다. 앱 빌드 추적에서 `rustc`·Cargo 호출은 0회이며 추적용 재빌드 ELF와 계측 ELF가 일치했다. [V159 기록](../../target/native-v168/final-stabilization/release-review/linux-v159.log) · [FastAPI](../../target/native-v168/final-stabilization/release-review/v159-fastapi/baseline-comparison.json) · [보호 파일](../../target/native-v168/final-stabilization/release-review/protected-files.json) · [앱 빌드 추적](../../target/native-v168/final-stabilization/release-review/linkage/build.execve)

후보 컴파일러 SHA-256

```text
ee0359849c7c838562a9db54da581998f1069e37eb3ec86e4625ac057e32bba1
```
