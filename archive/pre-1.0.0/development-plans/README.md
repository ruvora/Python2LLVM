# pyrustc 개발 계획

[V172~V180 단축 개발 계획](V172-V180.md)을 주 계획으로 적용한다. [V172~V205 계획](V172-V205-backlog.md)은 장기 확장 백로그로 관리한다.

공식 기준선은 Linux x86-64 V171 r8이다. V172-r1은 동결 후보의 기존 529개 게이트를 검증 중이다. [V171 공식 릴리스](../design/architecture-design-v171/09-offline-restore.md) · [V172-r1 통합 안정화 기록](../design/architecture-design-v172/06-r1-stabilization-review.md)

V173부터 기능군 단위로 개발하고, 승인된 후속 작업과 동결 후보 검증을 병행한다. 기존 정량 근거가 동일성 요건을 충족하면 `EQUIVALENT`로 기록한다. [개발·리뷰 운영 및 정량 판정](V172-V180.md)

V173의 메서드·바인딩, 클래스, 예외·정리, 반복, 모듈은 한 설계에서 검토한다. [V173 통합 설계](../design/architecture-design-v173/00-native-program-execution.md)

V174는 소유권·수명 분석, 저장 위치 선택, 호환 런타임 경계 및 정리를 하나의 설계에서 검토한다. [V174 통합 상세 설계](../design/architecture-design-v174/01-integrated-memory-runtime-design.md)
