# Decisions to review

The specification left these open. Change any you disagree with.

| Topic | Choice |
|---|---|
| `extends` grammar | a class lists at most one class, plus interfaces; interfaces may extend interfaces |
| `T?` and `Option<T>` | the same type |
| Null | classes, interfaces, arrays, dictionaries and optionals can be null; strings and structs cannot |
| Exception types | ordinary classes used as `Result` errors; nothing is thrown |
| Unrecoverable failures | print a message and exit with code 101 |
| Destructors | run only through `dispose()`, in every profile |
| `defer` order | newest first, at the end of the enclosing block |
| Slices | both ends included, like `for ... to`; the result is a copy |
| Fixed arrays | a `T[N]` can be used where a `T[]` is wanted, but cannot change length |
| `const` arrays and objects | the name is fixed; the contents can still change |
| `match` | exhaustive for enums, `bool`, optionals, results; no ranges |
| Imports | `import "path.ooph";` with one shared set of top-level names |
| Profile selection | a command-line option |
| Overloads | return type alone cannot differ; literals prefer `int` and `double` |
| `decimal` | 6 places, rounds half away from zero, no `^` |
| Float to integer | a fraction is an error, as is out of range |
| Uninitialized values | zero or empty; a `Result` must be given a value |

## Added beyond the specification
These have no spec behind them yet:

- String joining with `+`, the string and array methods, `write`, `readLine`, `args`, `random`, `clockMillis`
- File functions that return `Result`
- Generic functions with explicit types, such as `largest<int>(list)`.
  Because of this, `a < b > (c)` is read as a generic call.
- Deep recursion stops with a "stack overflow" message (about 6 MB of stack, 768 KB on Windows)

## Lambdas, threads, networking and C calls

| Topic | Choice |
|---|---|
| Lambdas | `func(x: int) -> int { ... }`; capture by copy |
| Function types | `func(int) -> int` |
| Namespaces | `namespace name;` per file, used as `name.thing` |
| Threads | no shared memory; text passed by copy, to keep "safe by default" |
| Networking | TCP, text, no encryption |
| C calls | `extern func`, `extern link`, `extern source`, and a `pointer` type |

## Privacy and C imports

| Topic | Choice |
|---|---|
| Privacy | private means private to the file; `private` hides a member from its own file too |
| C imports | `import "x.h" as name;`, with the library found automatically |

## Data enums and class checks

| Topic | Choice |
|---|---|
| Enums with data | `Add(Expr, Expr)`, matched with `case Expr.Add(a, b)` |
| Class checks | `x is T`, and `x as T` giving `T?` |
| C compiler | Zig ships with the downloads; `CC` overrides it |

## Bits, ranges, formatting and callbacks

| Topic | Choice |
|---|---|
| Bit operators | `& \| ~ xor << >>`; they bind tighter than comparisons |
| Conversions | dropping a fraction is now an error (this changes old behaviour) |
| `match` ranges | `case a..b`, both ends included, no overlaps |
| Formatted strings | `$"..."` with `{value:format}` |
| C callbacks | named functions and lambdas that capture nothing |

## Libraries, memory and debugging

| Topic | Choice |
|---|---|
| Libraries | git or folder sources in `oophaga.toml`; no central index yet |
| Memory | one collector for all profiles, so embedded and bare-metal free memory too |
| Debugger | source lines mapped into the C build, used through gdb or lldb |

## Known limits
- The collector is conservative: now and then it may keep memory a little longer than needed.
- On `embedded` and `bare-metal`, collection pauses the program when the pool fills.
- Deep recursion on `bare-metal` is not detected unless you define `OO_STACK_MAX`.
- If a struct method grows the very array that holds that struct, later writes by the method are lost.
- Generic types are only checked once they are used.
- `bare-metal` has been tested by linking on a PC, not on real hardware.
