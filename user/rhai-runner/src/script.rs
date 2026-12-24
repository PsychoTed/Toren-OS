// SPDX-License-Identifier: MIT OR Apache-2.0
//! The script engine and its limits (ADR-0040), apart from the system calls so that the host
//! tests run the same engine with the same settings.
//!
//! A script sees only what is registered here: the Rhai language with its standard package
//! (strings, arrays, maps, maths, blobs), `print` and `debug`, the constant `ARGS` (its
//! arguments, an array of strings) and `exit`. It has no functions for files, the network,
//! time or other processes, no `import` (`no_module`) and no `eval`.

extern crate alloc;

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use rhai::{Dynamic, Engine, EvalAltResult, Position, Scope};

/// What a script may use. Fixed in this version; a future `rhai --limit` would only lower them.
pub struct Limits {
    /// Rhai operations (roughly: expression nodes evaluated).
    pub operations: u64,
    /// Wall-clock time, checked every [`CLOCK_EVERY`] operations.
    pub time_ns: u64,
    /// Nested function calls.
    pub call_levels: usize,
    /// Nested expressions at the top level and inside functions.
    pub expr_depth: usize,
    pub fn_expr_depth: usize,
    /// One string, in bytes; one array or map, in elements.
    pub string_bytes: usize,
    pub array_len: usize,
    pub map_len: usize,
    /// All values and the parsed script together, in bytes. Checked before every operation. The
    /// heap has 4 MiB more, for what a single operation may add.
    pub memory_bytes: usize,
    /// Variables in scope and functions defined.
    pub variables: usize,
    pub functions: usize,
    /// The script file itself.
    pub source_bytes: usize,
}

pub const LIMITS: Limits = Limits {
    operations: 10_000_000,
    time_ns: 60_000_000_000,
    call_levels: 48,
    expr_depth: 64,
    fn_expr_depth: 32,
    string_bytes: 1 << 20,
    array_len: 100_000,
    map_len: 100_000,
    memory_bytes: 12 << 20,
    variables: 1024,
    functions: 256,
    source_bytes: 256 * 1024,
};

/// How often the time limit is checked, in operations.
pub const CLOCK_EVERY: u64 = 4096;

/// Why a script did not end normally. Positions are 1-based; 0 when Rhai has none.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The script does not parse. `detail` is Rhai's own English text (data, ADR-0040).
    Syntax {
        line: usize,
        column: usize,
        detail: String,
    },
    /// An error while it ran, such as a missing variable or a type mismatch; same `detail`.
    Runtime {
        line: usize,
        column: usize,
        detail: String,
    },
    Operations,
    Time,
    CallDepth,
    /// The script used more than [`Limits::memory_bytes`].
    Memory,
    /// A string, array or map grew past its limit, or too many variables or functions;
    /// `what` is Rhai's name for it ("Length of string", "Size of array", ...).
    Size {
        what: String,
    },
}

/// The engine every script runs in, with [`LIMITS`] or `limits`. Also what
/// `tools/rhai-api` lists for the script API reference.
pub fn engine(print: fn(&str), now: fn() -> u64, used: fn() -> usize, limits: &Limits) -> Engine {
    let mut engine = Engine::new();
    engine
        .set_max_operations(limits.operations)
        .set_max_call_levels(limits.call_levels)
        .set_max_expr_depths(limits.expr_depth, limits.fn_expr_depth)
        .set_max_string_size(limits.string_bytes)
        .set_max_array_size(limits.array_len)
        .set_max_map_size(limits.map_len)
        .set_max_variables(limits.variables)
        .set_max_functions(limits.functions)
        .set_max_strings_interned(256);
    // `eval` would run a string built at run time; scripts are read as written.
    engine.disable_symbol("eval");
    // Rhai's own `exit` ends a script like a `return` at the top: its value would be lost
    // among ordinary results. This one carries the code to `classify`.
    engine.register_fn("exit", || -> Result<(), Box<EvalAltResult>> {
        Err(exit(0))
    });
    engine.register_fn(
        "exit",
        |code: rhai::INT| -> Result<(), Box<EvalAltResult>> { Err(exit(code.clamp(0, 255) as u8)) },
    );
    engine.register_fn("exit", |value: Dynamic| -> Result<(), Box<EvalAltResult>> {
        Err(EvalAltResult::ErrorMismatchDataType(
            "i64".into(),
            value.type_name().into(),
            Position::NONE,
        )
        .into())
    });
    engine.on_print(print);
    engine.on_debug(move |text, _, _| print(text));
    let deadline = now().saturating_add(limits.time_ns);
    let memory = limits.memory_bytes;
    engine.on_progress(move |ops| {
        if ops % CLOCK_EVERY == 0 && now() >= deadline {
            return Some(Dynamic::from(Stop::Time));
        }
        // Also what Rhai does not measure: a map that gets new keys through `m[key] = value`
        // (DOS-226), and many values that are each small enough.
        (used() > memory).then(|| Dynamic::from(Stop::Memory))
    });
    engine
}

/// Run `source` with `args` as `ARGS`. `print` receives each line a script prints (without the
/// line end). `now` is a monotonic clock in nanoseconds, `used` the bytes in use on the heap. The
/// exit code: 0 when the script ends, or the integer it passed to `exit` (clamped to 0..=255).
pub fn run(
    source: &str,
    args: &[&str],
    print: fn(&str),
    now: fn() -> u64,
    used: fn() -> usize,
    limits: &Limits,
) -> Result<u8, Failure> {
    let engine = engine(print, now, used, limits);
    let mut scope = Scope::new();
    let list: rhai::Array = args.iter().map(|a| Dynamic::from(a.to_string())).collect();
    scope.push_constant("ARGS", list);
    let ast = engine.compile_with_scope(&scope, source).map_err(|e| {
        let (line, column) = place(e.position());
        Failure::Syntax {
            line,
            column,
            detail: e.err_type().to_string(),
        }
    })?;
    match engine.run_ast_with_scope(&mut scope, &ast) {
        Ok(()) => Ok(0),
        Err(e) => classify(*e),
    }
}

/// What the runner adds to the Rhai language, for the generated reference (`tools/rhai-api`
/// checks that every function the runner registers is listed here).
#[allow(dead_code)] // read by tools/rhai-api, not by the runner
pub const OWN: &[(&str, &str)] = &[
    ("print(value)", "Print `value` as text on its own line."),
    (
        "debug(value)",
        "Print `value` in its debug form (strings in quotes) on its own line.",
    ),
    (
        "ARGS",
        "The script's arguments: an array of strings, the words after the file name. A constant.",
    ),
    ("exit()", "End the script with exit code 0."),
    (
        "exit(code: int)",
        "End the script with `code`, clamped to 0..=255.",
    ),
];

/// The code a script passed to `exit`.
#[derive(Clone, Copy)]
struct ExitCode(u8);

/// Why the runner itself ended a script.
#[derive(Clone, Copy)]
enum Stop {
    Time,
    Memory,
}

fn exit(code: u8) -> Box<EvalAltResult> {
    EvalAltResult::ErrorTerminated(Dynamic::from(ExitCode(code)), Position::NONE).into()
}

fn classify(error: EvalAltResult) -> Result<u8, Failure> {
    // An error inside a function arrives wrapped in `ErrorInFunctionCall`; the innermost one
    // says what happened, the outermost position is the line the user can find.
    let (line, column) = place(error.position());
    let inner = innermost(error);
    let (inner_line, inner_column) = place(inner.position());
    let (line, column) = if inner_line > 0 {
        (inner_line, inner_column)
    } else {
        (line, column)
    };
    match inner {
        EvalAltResult::ErrorTerminated(value, _) => {
            if let Some(ExitCode(code)) = value.clone().try_cast() {
                return Ok(code);
            }
            Err(match value.try_cast() {
                Some(Stop::Memory) => Failure::Memory,
                _ => Failure::Time,
            })
        }
        EvalAltResult::ErrorTooManyOperations(_) => Err(Failure::Operations),
        EvalAltResult::ErrorStackOverflow(_) => Err(Failure::CallDepth),
        EvalAltResult::ErrorDataTooLarge(what, _) => Err(Failure::Size { what }),
        EvalAltResult::ErrorTooManyVariables(_) => Err(Failure::Size {
            what: "Number of variables".into(),
        }),
        EvalAltResult::ErrorParsing(kind, _) => Err(Failure::Syntax {
            line,
            column,
            detail: kind.to_string(),
        }),
        other => Err(Failure::Runtime {
            line,
            column,
            detail: detail(&other),
        }),
    }
}

fn innermost(mut error: EvalAltResult) -> EvalAltResult {
    loop {
        match error {
            EvalAltResult::ErrorInFunctionCall(_, _, inner, _)
            | EvalAltResult::ErrorInModule(_, inner, _) => error = *inner,
            other => return other,
        }
    }
}

/// Rhai's message without its own " (line x, position y)" suffix: the runner prints the place
/// first, in the user's language.
fn detail(error: &EvalAltResult) -> String {
    let mut text = error.to_string();
    if let Some(at) = text.rfind(" (line ") {
        text.truncate(at);
    }
    text
}

fn place(at: Position) -> (usize, usize) {
    (at.line().unwrap_or(0), at.position().unwrap_or(0))
}

/// Replace control characters other than tab with U+FFFD, so a script cannot move the cursor,
/// clear the screen or change colours on the console it prints to.
pub fn clean(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\t' => c,
            c if c.is_control() => '\u{fffd}',
            c => c,
        })
        .collect()
}

/// The script's arguments: the words after its file name, split on spaces.
pub fn split_args(rest: &str) -> Vec<&str> {
    rest.split(' ').filter(|a| !a.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::{Cell, RefCell};

    std::thread_local! {
        static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    fn record(text: &str) {
        OUT.with(|o| o.borrow_mut().push(text.to_string()));
    }

    fn clock() -> u64 {
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos() as u64
    }

    /// Counts what each thread has allocated: the tests run at the same time.
    struct Counting;

    #[global_allocator]
    static HEAP: Counting = Counting;

    std::thread_local! {
        static USED: Cell<usize> = const { Cell::new(0) };
    }

    // SAFETY: the system's allocator does the work.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            USED.set(USED.get().wrapping_add(layout.size()));
            // SAFETY: the caller's promise.
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
            USED.set(USED.get().wrapping_sub(layout.size()));
            // SAFETY: the caller's promise.
            unsafe { System.dealloc(at, layout) }
        }
    }

    /// 0 if this thread has freed more than it allocated.
    fn used() -> usize {
        usize::try_from(USED.get() as isize).unwrap_or(0)
    }

    fn eval(source: &str, args: &[&str]) -> (Result<u8, Failure>, Vec<String>) {
        OUT.with(|o| o.borrow_mut().clear());
        let r = run(source, args, record, clock, used, &LIMITS);
        (r, OUT.with(|o| o.borrow().clone()))
    }

    #[test]
    fn prints_and_reads_its_arguments() {
        let (r, out) = eval(
            "let x = 6; print(x * 7); print(ARGS.len()); print(ARGS[1]); debug(1.5);",
            &["a", "b"],
        );
        assert_eq!(r, Ok(0));
        assert_eq!(out, ["42", "2", "b", "1.5"]);
    }

    #[test]
    fn exit_sets_the_code() {
        assert_eq!(eval("exit(3); print(1);", &[]), (Ok(3), vec![]));
        assert_eq!(eval("exit(999)", &[]).0, Ok(255));
        assert_eq!(eval("exit(-4)", &[]).0, Ok(0));
        assert!(eval("exit(\"x\")", &[]).0.is_err());
        assert_eq!(eval("exit()", &[]).0, Ok(0));
        assert_eq!(eval("fn f() { exit(7) } f()", &[]).0, Ok(7));
    }

    #[test]
    fn args_are_constant() {
        let (r, _) = eval("ARGS = [];", &[]);
        assert!(matches!(
            r,
            Err(Failure::Syntax { line: 1, .. }) | Err(Failure::Runtime { .. })
        ));
    }

    #[test]
    fn syntax_errors_have_a_place() {
        let (r, _) = eval("let a = 1;\nlet = ;", &[]);
        let Err(Failure::Syntax { line, detail, .. }) = r else {
            panic!("{r:?}")
        };
        assert_eq!(line, 2);
        assert!(!detail.is_empty());
    }

    #[test]
    fn runtime_errors_have_a_place_inside_functions() {
        let (r, _) = eval("fn f() {\n  nosuch\n}\nf();", &[]);
        let Err(Failure::Runtime { line, detail, .. }) = r else {
            panic!("{r:?}")
        };
        assert_eq!(line, 2);
        assert!(detail.contains("nosuch"), "{detail}");
        assert!(!detail.contains("(line"), "{detail}");
    }

    /// [`LIMITS`] with fewer operations: the full count takes seconds in a debug build.
    const QUICK: Limits = Limits {
        operations: 200_000,
        ..LIMITS
    };

    #[test]
    fn endless_loops_stop() {
        assert_eq!(
            run("loop {}", &[], record, clock, used, &QUICK),
            Err(Failure::Operations)
        );
        let short = Limits {
            time_ns: 0,
            ..LIMITS
        };
        assert_eq!(
            run("loop {}", &[], record, clock, used, &short),
            Err(Failure::Time)
        );
    }

    #[test]
    fn deep_recursion_stops_within_the_workers_stack() {
        // The runner's worker has 4 MiB of stack. An unoptimized host build needs several
        // times the stack per level of the release build on Toren (which passes this in 1 MiB),
        // so passing here leaves a wide margin there.
        const TOP_NEST: usize = 30;
        const FN_NEST: usize = 13;
        let deepest = std::thread::Builder::new()
            .stack_size(4 << 20)
            .spawn(|| {
                // The deepest expressions each limit admits.
                let nest = |n: usize| format!("{}1{}", "(".repeat(n), ")".repeat(n));
                let call = format!("fn f(n) {{ let x = {}; f(n + x) }} f(0);", nest(FN_NEST));
                (
                    eval("fn f(n) { f(n + 1) } f(0);", &[]).0,
                    eval(&call, &[]).0,
                    eval(&format!("print({});", nest(TOP_NEST)), &[]).0,
                    eval(&format!("print({});", nest(TOP_NEST + 1)), &[])
                        .0
                        .is_err(),
                )
            })
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(
            deepest,
            (
                Err(Failure::CallDepth),
                Err(Failure::CallDepth),
                Ok(0),
                true
            )
        );
    }

    #[test]
    fn values_stay_small() {
        // Smaller limits than [`LIMITS`]: Rhai measures a value again after every change,
        // which takes seconds at full size in a debug build.
        let small = Limits {
            string_bytes: 4096,
            array_len: 1000,
            map_len: 1000,
            ..LIMITS
        };
        for source in [
            "let s = \"x\"; loop { s += s; }",
            "let a = []; loop { a.push(1); }",
            "let m = #{}; for i in 0..2000 { m += #{}; m[`k${i}`] = i; }",
        ] {
            let r = run(source, &[], record, clock, used, &small);
            assert!(matches!(r, Err(Failure::Size { .. })), "{source}: {r:?}");
        }
    }

    #[test]
    fn a_script_has_a_memory_limit() {
        let small = Limits {
            memory_bytes: 1 << 20,
            ..LIMITS
        };
        for source in [
            // Rhai measures a map that gets a new key only when it is used again (DOS-226).
            "let m = #{}; for i in 0..100000 { m[`k${i}`] = i; }",
            // Each value is small enough.
            "let a = []; loop { let b = []; b.pad(1000, 0); a.push(b); }",
        ] {
            let r = run(source, &[], record, clock, used, &small);
            assert_eq!(r, Err(Failure::Memory), "{source}");
        }
        let (r, _) = eval("let m = #{}; for i in 0..2000 { m[`k${i}`] = i; }", &[]);
        assert_eq!(r, Ok(0));
    }

    #[test]
    fn nothing_outside_the_language() {
        for source in [
            "import \"x\" as y;",
            "eval(\"1\")",
            "timestamp()",
            "open(\"/a\")",
        ] {
            let (r, _) = eval(source, &[]);
            assert!(r.is_err(), "{source}: {r:?}");
        }
    }

    #[test]
    fn control_characters_are_replaced() {
        assert_eq!(clean("a\u{1b}[2Jb\tc\r"), "a\u{fffd}[2Jb\tc\u{fffd}");
        assert_eq!(split_args(" a  b "), ["a", "b"]);
    }
}
