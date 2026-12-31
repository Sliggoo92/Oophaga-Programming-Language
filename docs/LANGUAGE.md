# Oophaga language and API reference (compiler 0.3.1)

Every block that contains `func main` is compiled by the test suite.

## 1. A program

```ooph
func main() -> void {
    print("Hello from Oophaga!");
}
```

A program starts at `main` in the file you compile. It returns `void`, or `int` for an exit code.
The top level may hold `import`, `var`, `const`, `func`, `class`, `struct`, `interface` and `enum`.
Comments are `//` and `/* */`.

## 2. Types

| Type | Meaning | Default |
|---|---|---|
| `int`, `uint` | 32-bit integers | `0` |
| `int8`…`int64`, `uint8`…`uint64` | sized integers | `0` |
| `float`, `double` | 32 and 64-bit floating point | `0.0` |
| `decimal` | exact, 6 decimal places, about ±9.2 trillion | `0.0` |
| `bool` | `true` or `false` | `false` |
| `char` | one Unicode code point, `'a'` | empty |
| `string` | immutable UTF-8 text, `"abc"` | `""` |
| `T[]`, `T[N]` | dynamic and fixed arrays | empty / N defaults |
| `Dictionary<K, V>` | hashed map that keeps insertion order | empty |
| `T?` or `Option<T>` | a value or `null` (the two are the same type) | `null` |
| `Result<T, E>` | success value or error | none, must be set |
| classes, interfaces | references | `null` |
| `func(A, B) -> R` | a function value | `null` |
| `pointer` | an address handed out by C | `null` |
| structs | values, copied on assignment | field defaults |
| enums | named integers | first value |

## 3. Statements and operators

```ooph
const LIMIT: int = 10;

func add(a: int, b: int) -> int { return a + b; }
func add(a: float, b: float) -> float { return a + b; }

func main() -> void {
    var total: int = 0;
    for i: int = 0 to LIMIT - 1 {          // both ends included
        if i == 3 then { continue; } else if i == 8 then { break; }
        total += i;
    }
    while total > 0 then { total--; }
    do { total++; } while total < 5;
    foreach letter: char in "abc" { print(letter); }
    match total {
        case 1, 2 then { print("low"); }
        else then { print("other"); }
    }
    print(add(2, 3));
    print(2 ^ 10);
    print(0 < total < 10);
    print(if total > 0 then "yes" else "no");
    print(total > 0 and not (total == 3) or false);
}
```

Operators: `+ - * / %`, `^` (power), `== <> < > <= >=`, `and or not`,
`= += -= *=`, and `++ --` as statements. Bit operators are in section 18. There are no implicit conversions.

`match` works on integers, `char`, `string`, `bool`, enums, optionals and results.
A case can be a range such as `case 1..10` or `case 'a'..'z'`, with both ends included.
Ranges work on integers and characters and may not overlap.

There is no fall-through. Enum, `bool`, optional and result matches must cover every case
or have `else`.

## 4. Built-in API

### Global functions

| Call | What it does |
|---|---|
| `print(x)` | writes a number, `bool`, `char`, `string` or enum name, then a newline |
| `write(x)` | the same without the newline |
| `readLine()` | `string?`, one line of input; `null` at the end |
| `args()` | `string[]` of command-line arguments |
| `random(lo, hi)` | a whole number, both ends included; not for security |
| `randomSeed(n)` | makes `random` repeatable |
| `clockMillis()` | `int64` from a steady clock, for timing (always 0 on bare-metal) |
| `assert(cond)` | stops the program if `cond` is false |
| `ok(value)`, `ok()` | a successful `Result` (the type must be clear from context) |
| `err(error)` | a failed `Result` |

### Numbers and characters

| Method | Works on |
|---|---|
| `toInt() toUint() toInt8()`…`toUint64()` | numbers, `char`, enums |
| `toFloat() toDouble() toDecimal()` | numbers |
| `toChar()` | integers |
| `abs()` | signed integers, floats, `decimal` |
| `min(x)`, `max(x)` | numbers of the same type |
| `sqrt()` | `float`, `double` |
| `floor() ceil() round() trunc()` | `float`, `double`, `decimal` |

A conversion that would lose something stops the program: a value out of range, or a fraction when
converting to an integer. Say what you mean first with `round()`, `floor()`, `ceil()` or `trunc()`:
`price.round().toInt()`.

### Strings
Join with `+` and `+=`. Both sides must be strings, so call `toString()` on other values.
Numbers, `decimal`, `bool`, `char` and enums all have `toString()`.
Positions count code points from 0.

| Member | What it does |
|---|---|
| `s.length` | number of characters |
| `s[i]` | the `char` at `i` |
| `s[lo..hi]` | part of the text, both ends included |
| `s.contains(t)`, `startsWith(t)`, `endsWith(t)` | tests |
| `s.indexOf(t)` | `int?`, the first position |
| `s.split(sep)` | `string[]`; an empty `sep` splits into characters |
| `parts.join(sep)` | on `string[]` |
| `s.replace(from, to)` | every match |
| `s.trim()` | without surrounding spaces and newlines |
| `s.toUpper()`, `s.toLower()` | ASCII letters only |
| `s.parseInt()`, `parseInt64()`, `parseDecimal()`, `parseDouble()` | optional; `null` if the text is not a number |

### Arrays

| Member | Arrays | What it does |
|---|---|---|
| `a.length` | all | number of items |
| `a[i]` | all | read or write, checked, from 0 |
| `a[lo..hi]` | all | a new copy, **both ends included**; `a[i..i-1]` is empty |
| `a.add(x)` | `T[]` | append |
| `a.removeAt(i)` | `T[]` | remove and shift down |
| `a.clear()` | `T[]` | remove everything |
| `a.sort()` | numbers, `char`, `string` | ascending, in place |
| `a.reverse()` | all | in place |
| `a.map(f)`, `a.filter(f)` | all | a new array, using a function |
| `a.contains(x)`, `a.indexOf(x)` | all but structs, optionals, nested arrays | `bool` and `int?` |

Arrays are references: assigning one shares it. `int[3][4]` is 3 rows of 4.

### Dictionaries
Keys may be integers, `char`, `string`, `bool` or enums.

| Member | What it does |
|---|---|
| `d[k]` | read (stops if missing), or assign to insert |
| `d.contains(k)` | is the key present |
| `d.remove(k)` | remove; returns whether it was there |
| `d.length` | number of entries |
| `d.keys()`, `d.values()` | copies as arrays, in insertion order |

Literals: `["a": 1, "b": 2]`, or `[:]` for empty. `foreach` over a dictionary visits its keys.

### Optionals
`o == null`, `o <> null`, `o.hasValue()`, `o.value()` (stops if empty), `o.valueOr(x)`,
and `match` with `case some(x)` and `case null`.

### Results
`r.isOk()`, `r.isErr()`, `r.value()`, `r.error()`, `r.valueOr(x)`,
and `match` with `case ok(x)` (`case ok()` for `Result<void, E>`) and `case err(e)`.
A call that returns a `Result` cannot be ignored.

### Files

Text files only. Each call that can fail returns a `Result`.

| Call | Returns |
|---|---|
| `readFile(path)` | `Result<string, Error>` |
| `writeFile(path, text)` | `Result<void, Error>`, replaces the file |
| `appendFile(path, text)` | `Result<void, Error>` |
| `deleteFile(path)` | `Result<void, Error>` |
| `fileExists(path)` | `bool` |

```ooph
func main() -> void {
    var path: string = "notes.tmp";
    match writeFile(path, "one\ntwo") {
        case ok() then { print("saved"); }
        case err(e) then { print(e.message); }
    }
    match readFile(path) {
        case ok(text) then { print(text.split("\n").length); }
        case err(e) then { print(e.message); }
    }
    deleteFile(path).value();
}
```

Input, arguments and files are not available on `bare-metal`.

## Generic functions

The types are written out at each call. Nothing is guessed.

```ooph
func firstOf<T>(items: T[]) -> T { return items[0]; }

func main() -> void {
    print(firstOf<string>(["a", "b"]));
}
```

### Error and Exception
Two built-in classes, each with `message: string` and a constructor taking it.
Extend either one for your own error types.

```ooph
class ParseError extends Error {
    export ParseError() { super("bad input"); }
}

func parse(n: int) -> Result<int, Error> {
    if n < 0 then { return err(new ParseError()); }
    return ok(n * 2);
}

func main() -> void {
    match parse(-1) {
        case ok(v) then { print(v); }
        case err(e) then { print(e.message); }
    }
    var name: string?;
    print(name.valueOr("nobody"));
}
```

## 5. Classes, interfaces and structs

```ooph
interface Drawable {
    func draw() -> void { print("Drawing"); }   // default
    func name() -> string;                      // must be implemented
}

class Entity {
    var _hp: int = 100;
    export static var count: int = 0;
    export const id: int;

    export Entity() { id = Entity.count; Entity.count++; }
    ~Entity() { print("removed"); }

    export property hp: int {
        get { return _hp; }
        set(value: int) { _hp = if value < 0 then 0 else value; }
    }
}

class Frog extends Entity, Drawable {
    export Frog() { super(); }
    override func name() -> string { return "Frog"; }
    override func draw() -> void { print(name()); }
}

struct Vector2 {
    export var x: double = 0.0;
    export var y: double = 0.0;
    export Vector2() {}
    export Vector2(x: double, y: double) { self.x = x; self.y = y; }
    export func length() -> double { return (x * x + y * y).sqrt(); }
}

class Box<T> {
    var item: T;
    export Box(item: T) { self.item = item; }
    export func get() -> T { return item; }
}

enum Color { Red, Green = 5, Blue }

func main() -> void {
    var f: Frog = new Frog();
    var d: Drawable = f;
    d.draw();
    f.hp -= 500;
    print(f.hp);
    var v: Vector2 = new Vector2(3.0, 4.0);
    print(v.length());
    var b: Box<string> = new Box<string>("hi");
    print(b.get());
    print(Color.Blue);
    print(Color.Blue.toInt());
    f.dispose();
}
```

- Everything is private to its file. Code in the same file can use it; `export` shares it with other files.
  Mark a class or struct member `private` to hide it from the rest of its own file too.
  Interface methods are always public.
- `override` is required when replacing an inherited method, which must be visible and not `private`.
- One parent class, any number of interfaces, all listed after `extends`.
- `super.method()` calls the parent version. `this(...)` or `super(...)` must come first in a constructor.
- `dispose()` is built into every class. It runs the destructor chain once.
  The garbage collector never runs destructors.
- Generic classes, structs, interfaces and free functions are supported. Methods cannot be generic.

## 6. `defer`

```ooph
func work() -> void {
    defer print("second");
    defer { print("first"); }
    print("working");
}

func main() -> void { work(); }
```

Deferred statements run when their block is left (end, `return`, `break`, `continue`),
newest first. A return value is worked out before they run. They do not run after a runtime error.

## 7. Imports

```
import "shapes.ooph";              // names are used directly
import "shapes.ooph" as shapes;    // or as shapes.Square, shapes.area(s)
import "raylib.h" as rl;           // a C header; it must be given a name
```

A path is relative to the importing file. Only `export`ed top-level names are visible from another file,
and only to files that import it directly. Top-level names must be unique across a program.
An `as` name is a label for the compiler, not a variable: it cannot be stored or passed around.

## 8. Profiles and the command line

    oophaga build|run|check|emit-c|emit-asm file.ooph [-o out] [--profile p] [--heap bytes]
    oophaga file.ooph arguments for your program

| Profile | Memory | Needs |
|---|---|---|
| `managed` (default) | garbage collected | C library |
| `embedded` | garbage collected, inside a fixed pool (64 KB unless `--heap`) | C library |
| `bare-metal` | the same | no C library |

Memory is freed on every profile. On `embedded` and `bare-metal` the collector runs when the pool
fills, which pauses the program briefly, so allocate up front in timing-critical code. Do not
allocate inside interrupt handlers. The pool holds small blocks in 512-byte pages, so a few kilobytes
of it go to bookkeeping and part-filled pages.

For `bare-metal`, `build` writes an object file. Your startup code calls
`int oophaga_main(void)` and you supply:

```c
void oo_putc(char c);       /* output one byte */
void oo_halt(int code);     /* stop; must not return */
```

Printing `float` or `double` is not available there. Float `sqrt`, `^`, `%` and rounding may need
a math library, and 64-bit math may need the compiler's support library (`libgcc`).
To cross-compile, set `CC` and `OOFLAGS`, for example
`CC=arm-none-eabi-gcc OOFLAGS="-mcpu=cortex-m0 -mthumb"`.

## 9. Runtime errors

The program prints `runtime error (file:line): reason` and exits with code 101.
Causes: integer or decimal overflow, division by zero, bad conversion, index or slice out of range,
missing dictionary key, null reference, empty `value()`, failed `assert`, out of memory.
Out-of-memory errors do not point to a real line.

## 10. Functions as values

A named function or a lambda can be stored, passed and called.

```ooph
func twice(n: int) -> int { return n * 2; }

func main() -> void {
    var by: int = 5;
    var add: func(int) -> int = func(x: int) -> int { return x + by; };
    var ops: (func(int) -> int)[] = [twice, add];
    foreach f: func(int) -> int in ops { print(f(10)); }
    print([1, 2, 3].map(twice).length);
}
```

A lambda takes a **copy** of each outer local when it is created, and cannot assign to it.
Objects and arrays are references, so their contents are still shared. Inside a class method a lambda
can use `self`; inside a struct method it cannot. To use an object's method as a value, wrap it in a lambda.

## 11. Namespaces

Put `namespace geo;` at the top of a file. Other files import it and write `geo.name`.
Inside the namespace the short name works. One namespace per file; no nesting.
See `examples/namespaces/`.

## 12. Threads

Threads share no objects. Each gets its own copy of globals, set up again when it starts.
Only text travels between them. Managed profile only.

| Call | What it does |
|---|---|
| `spawn(worker, input)` | starts `func worker(input: string) -> string`; returns an `int` id |
| `waitFor(id)` | waits and returns the worker's result |
| `channel()` | a new message queue; returns an `int` |
| `send(ch, text)` | `false` if the channel is closed |
| `receive(ch)` | `string?`, waits; `null` once closed and empty |
| `closeChannel(ch)` | wakes all receivers |

```ooph
func shout(input: string) -> string { return input.toUpper(); }

func main() -> void {
    var id: int = spawn(shout, "hello");
    print(waitFor(id));
}
```

Lines printed by different threads at once can mix. The program ends when `main` ends,
so wait for threads whose work you need.

## 13. Networking

Plain TCP carrying text. No encryption.

| Call | Returns |
|---|---|
| `netListen(host, port)` | `Result<int, Error>`; `"127.0.0.1"` is local only, `"0.0.0.0"` is open to the network; port 0 picks one |
| `netPort(server)` | the port in use |
| `netAccept(server)` | `Result<int, Error>`, waits for a client |
| `netConnect(host, port)` | `Result<int, Error>` |
| `netSend(socket, text)` | `Result<void, Error>` |
| `netReceive(socket)` | `Result<string, Error>`; up to 4 KB, `""` when the other side closed |
| `netClose(socket)` | nothing |

One `netReceive` may return part of a message, so mark where your messages end.
Long non-ASCII text can be split inside a character. See `examples/network.ooph`.

## 14. Calling C

Import the header and use what is in it.

```ooph
import "math.h" as math;
import "stdlib.h" as std;

func main() -> void {
    print(math.sqrt(81.0));
    print(std.atoi("42") + 1);
}
```

The compiler reads the header with your C compiler. You get its functions, structs, enum values
(as `int` constants) and simple `#define` constants, including struct ones such as raylib's `WHITE`.
Only what you mention is brought in.

**Linking is automatic.** If `name.c` sits beside `name.h`, it is compiled in. Otherwise the compiler
asks `pkg-config` for a library named after the header, then tries `-lname`. If neither works
(a library whose name differs from its header), add `extern link "name";`.
Extra search folders go in `OOFLAGS`, for example `OOFLAGS="-I/opt/include -L/opt/lib"`.

| C | Oophaga |
|---|---|
| `int`, `long`, `size_t` and other integers | the integer type of the same size |
| `char` | `int8` |
| `float`, `double`, `_Bool` | `float`, `double`, `bool` |
| `const char *` | `string` (a returned one is copied; C keeps the original) |
| `int *`, `float *` and similar parameters | `int[]`, `float[]` |
| other pointers | `pointer` |
| struct | a struct with `new name()` and `new name(all, fields)` |
| array field `int tag[2]` | fields `tag_0`, `tag_1` |

**Not brought in:** variadic functions such as `printf`, inline functions, macros that take
arguments, unions and bit fields. Using one gives an error saying why. Wrap it in a small C file.

### Callbacks

Where C takes a function pointer, pass a named function, a lambda that uses no outer variables,
or `null`. This works with imported headers and with `extern func f(h: func(int) -> void) -> void;`.

```ooph
import "stdlib.h" as std;

func goodbye() -> void { print("bye"); }

func main() -> void {
    std.atexit(goodbye);
    print("working");
}
```

A callback may take numbers, pointers, structs and strings (copied), but cannot return a string.
It must be called on a thread Oophaga started, so libraries that call from their own threads,
such as audio callbacks, are not supported. A runtime error inside a callback ends the program.

**C code is not checked.** Passing a short array where C expects a long one can corrupt memory.
C must not keep a pointer to an Oophaga array or string after a call returns, because the garbage
collector cannot see it.

You can still declare a function by hand, which is useful on `bare-metal`:

```
extern func sqrt(x: double) -> double;
extern link "m";
extern source "helper.c";
```

See `examples/cimport/` and `examples/ffi/`.

## 15. Errors and the editor

`check` and `build` report up to about 20 problems at once. A VS Code extension with highlighting and
error underlines is in `editor/vscode/`.

## 16. Enums that carry data

Any value of an enum may carry data, which `match` takes back out. This is the easy way to build trees.

```ooph
enum Expr {
    Number(int),
    Add(Expr, Expr),
    Zero
}

func eval(e: Expr) -> int {
    match e {
        case Expr.Number(n) then { return n; }
        case Expr.Add(a, b) then { return eval(a) + eval(b); }
        case Expr.Zero then { return 0; }
    }
}

func main() -> void {
    print(eval(Expr.Add(Expr.Number(2), Expr.Number(3))));
}
```

Use `_` to skip a piece. Every value must be covered, or add `else`. These enums are references,
a variable needs a starting value, and they are compared with `match`, not `==`.

## 17. Checking an object's class

`x is T` is `true` if the object is a `T` or a subclass of it. `x as T` gives a `T?`, which is `null`
when it is not.

```ooph
class Animal {}
class Frog extends Animal { var jumps: int = 3; }

func main() -> void {
    var a: Animal = new Frog();
    print(a is Frog);
    var f: Frog? = a as Frog;
    if f <> null then { print(f.value().jumps); }
}
```

## 18. Bit operators

For integers only. Both sides have the same type, except a shift count, which may be any integer.

| Operator | Meaning |
|---|---|
| `a & b`, `a \| b` | and, or |
| `a xor b` | exclusive or (`^` is power) |
| `~a` | flip every bit |
| `a << n`, `a >> n` | shift; `>>` keeps the sign of signed numbers |
| `&= \|= <<= >>=` | the assigning forms |

From loosest to tightest: comparisons, `|`, `xor`, `&`, shifts, `+ -`. So `x & 1 == 1` tests a bit.
Bits shifted off the end are dropped. A shift count below 0 or at least the type's width stops
the program. Numbers can be written as `0xFF` or `0b1010`, with `_` to group digits.

## 19. Formatted strings

A string starting with `$` may hold values in braces.

```ooph
func main() -> void {
    var name: string = "Frog";
    var price: decimal = 3.5;
    print($"{name} costs {price:.2}");
    print($"[{42:6}] [{42:-6}] [{42:06}] {255:x} {5:08b}");
}
```

| Format | Result |
|---|---|
| `{x:6}`, `{x:-6}` | padded to 6 characters, on the left or right |
| `{x:06}` | padded with zeros (numbers) |
| `{x:.2}`, `{x:8.2}` | decimal places (`float`, `double`, `decimal`) |
| `{x:x}`, `{x:X}`, `{x:b}` | hexadecimal or binary (integers) |

Write `{{` and `}}` for actual braces. Ordinary strings leave braces alone.
Places on floating point are not available on `bare-metal`.

## 20. Libraries

A library is a folder or git repository with `lib.ooph` (or `<name>.ooph`) at its top.
Give it `namespace name;` so its names cannot clash with yours, and `export` what others may use.

    oophaga add https://github.com/someone/physics        add it and fetch it
    oophaga add https://github.com/someone/physics#v1.2   a tag, branch or commit
    oophaga add ../my-library                             a local folder
    oophaga add https://github.com/you/libs//json         one folder of a repository
    oophaga install                                       fetch everything listed
    oophaga remove physics

Then:

```
import "physics" as physics;
```

`add` records the exact commit in `oophaga.toml`; keep that file in git and leave
`oophaga_modules/` out. Libraries may list their own libraries. Two that want different versions of
the same one are an error until your project picks. **A library is code that runs on your machine**,
including any C files it imports, so only add ones you trust. Fetching needs `git`.

## 21. Tools

    oophaga fmt app.ooph            tidy indentation and spacing
    oophaga fmt --check app.ooph    report without changing (for CI)
    oophaga debug app.ooph          build and open in gdb or lldb
    oophaga build app.ooph --debug  build for any debugger

The formatter keeps your line breaks and comments. It refuses to write anything that would change
the program's tokens.

In the debugger, set breakpoints by file and line (`break app.ooph:12`), step with `next` and `step`,
and print locals by name. A name used twice in one function shows with a number, such as `v7_i`.
Text shows as a C string; objects show as addresses.

The VS Code extension in `editor/vscode/` gives autocomplete, formatting, error underlines and
breakpoints. Autocomplete follows written types, so it may offer nothing after a more complex
expression.

`oophaga file.ooph` reuses the last build when nothing has changed. Set `OOPHAGA_CACHE=off` to
stop that, or to a folder to choose where builds are kept.

## 22. Shared libraries

`oophaga build app.ooph --shared` makes a `.so`, `.dll` or `.dylib` for a C program to load.
The program still has a `main`, which runs when the host calls `oophaga_library_init()`.
After that the host calls back through function pointers `main` handed to C.
Use one thread. A runtime error ends the host program.

## 23. Not available yet

A central package index, rich debugger views, encrypted or binary networking, binary files,
generic methods, callbacks that carry captured values, and `Set` or `List` types.
