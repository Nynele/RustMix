# Third-Party Notices

`RustMix` itself is licensed under the PolyForm Noncommercial License 1.0.0 (see [LICENSE](LICENSE)).

For Phase 2 virtual audio devices, `RustMix` integrates with the **unmodified, separately distributed** `usbip-win2` client driver package over the standard USB/IP wire protocol (`127.0.0.1` loopback). No `usbip-win2` source code or binaries are modified or committed to this repository.

---

## usbip-win2

- **Upstream:** <https://github.com/vadimgrn/usbip-win2>
- **Version pinned for Phase 2 spike:** `v.0.9.8.1`
- **Installer SHA-256 (`USBip-0.9.8.1-x64.exe`):** `38cad6d4432b52d5bb9409d9ad03b72fdffc4ada4cd3a48fbeca1a2752a8518a`
- **Installer SHA-256 (`USBip-0.9.8.1-arm64.exe`):** `cab7ff97f79275eeb5c5b8bb2eb3111ff6b6c4eead07d9bec9be5bd1e3a35800`
- **License:** BSD 2-Clause License

```text
BSD 2-Clause License

Copyright (c) 2021-2026, Vadym Hrynchyshyn <vadimgrn@gmail.com>

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

---

## References Audited (No Code Copied)

`crates/rustmix-virtual` is an original Rust implementation written from the USB/IP v1.1.1 and USB Audio Class 1.0 specifications. The following public repositories were audited for architectural and licensing context only:

- **`tarekwasfy01/Virtual-Cables`** — BSD-2-Clause (<https://github.com/tarekwasfy01/Virtual-Cables>)
- **`network-audio/usbip-audio`** — MIT (<https://github.com/network-audio/usbip-audio>)
- **`Niklas970/Faderust`** — MIT (<https://github.com/Niklas970/Faderust>)

---

## sofar (Rust Crate)

- **Upstream:** <https://github.com/andreiltd/sofar>
- **Version:** `0.4.2`
- **License:** Dual-licensed under MIT OR Apache-2.0 (used under MIT / Apache-2.0 terms)
- **Usage:** Pure-Rust AES69 SOFA reader and partitioned HRTF convolution engine in `crates/rustmix-dsp`.

---

## MIT KEMAR HRTF Dataset

- **Files bundled:**
  - `assets/hrtf/mit_kemar_normal_pinna.sofa` (SHA-256: `e7035994f5fd754058424c061380ee92b1d5ed58fccef2887a4266916616acdf`)
  - `assets/hrtf/mit_kemar_large_pinna.sofa` (SHA-256: `93a6f4e1a21fb2f16162fbe49508c35e5ddbcc60acfe7e3c4aa2847364d066d7`)
- **Source:** SOFA Conventions mirror of the MIT Media Lab KEMAR dataset (<https://sofacoustics.org/data/database/mit/>)
- **Authors / Citation:**
  > Gardner, W. G., and Martin, K. D. (1994). *HRTF Measurements of a KEMAR Dummy-Head Microphone*. MIT Media Lab Perceptual Computing Technical Report #280.
- **License Terms (MIT Media Laboratory, 1994):**
  > This data is Copyright 1994 by the MIT Media Laboratory. It is provided free with no restrictions on use, provided the authors are cited when the data is used in any research or commercial application.
- **Note on other datasets:** ShareAlike datasets (e.g., ARI, CC BY-SA 3.0) and restricted academic/proprietary HRTF datasets are **not** bundled in RustMix. Users may load any local AES69 `.sofa` file they hold rights to use via the **Load…** button in the Spatial Audio section.
