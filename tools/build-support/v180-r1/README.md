# V180-r1 service build inputs

`host-source/` is the frozen V178 transport source tree. The host builder stages it in its original layout and applies the V180 stream implementation and transport overlays. The packaging tools use its service lowering scripts with the V180 `build-v178-http-a4-stream.py` overlay.

`composed-shell.py` is the exact service declaration fixture from `install/native/payload/service/composed-shell.py` in the approved V180-r1 installer. The packager includes it as input to the existing service shape check. [v1.0.0 release evidence](../../../archive/releases/v1.0.0/README.md)
