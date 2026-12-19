# rhai

Scripts are [Rhai](https://rhai.rs/book/). These library packages are on: `CorePackage`, `LogicPackage`, `BasicMathPackage`, `BasicArrayPackage`, `BasicBlobPackage`, `BasicMapPackage`, and `MoreStringPackage`. Time and bit-field functions are off, and `eval` is disabled.

`import "lib" as lib;` reads `lib.rhai` next to the script; imports cannot leave that directory. JSON comes in through `parse_json(text)` and goes out through `map.to_json()`.
