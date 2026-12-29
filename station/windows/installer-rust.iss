; W1GIV Station for Windows with the Rust station app. installer.iss with the Rust parts chosen:
;   iscc /DVersion=1.2.3 /DSourceDir=..\..\rust\target\release /DNotices=..\..\rust-notices.txt station\windows\installer-rust.iss
#define Rust
#include "installer.iss"
