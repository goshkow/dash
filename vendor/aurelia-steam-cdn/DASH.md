# DASH integration

This is [Aurelia Steam CDN 5.4.1](https://github.com/Aurelia-Steam/aurelia-steam-cdn/tree/f71e23d9f5f19d856438267e480b87656c46a494). The source and licenses were copied from the crates.io package with SHA-256 `cc57372fe1cc0e85837136871de45294089af34c272c39042609f575ec9ccadf`. The library retains its original GPL-3.0-or-later license.

DASH changes dated 2026-12-26 add an optional read-only source for verified chunks, validate the chunk layout before modifying staged files, limit outstanding chunk writes, track compressed response bytes separately from installed bytes, and respect speed changes during transfers. In the new download_reusing entry point only selected files contribute to the progress callback. DASH credits unchanged files as it verifies them. The installer supplies only validated handles. Reused data must pass the same manifest checks as a resumed transfer. DASH still verifies the complete file before committing it.
