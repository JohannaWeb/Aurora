use std::time::{Duration, Instant};

use super::super::V8Runtime;
use crate::dom::Node;
use crate::js_engine::{EventLoopScheduler, JsRuntime};

/// Exports `add(a, b)`.
const ADD: &str =
    "const add = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 7, 1, 96, 2, 127, 127,
    1, 127, 3, 2, 1, 0, 7, 7, 1, 3, 97, 100, 100, 0, 0, 10, 9, 1, 7, 0, 32, 0, 32, 1, 106, 11]);
    const log = [];";

/// Runs the page's tasks until it has logged `count` things.
fn log(runtime: &mut V8Runtime, count: usize) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        runtime.tick(crate::clock::now());
        let logged = runtime.eval_to_string("log.length").unwrap();
        if logged.parse::<usize>().unwrap() >= count || Instant::now() > deadline {
            return runtime.eval_to_string("log.join()").unwrap();
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn modules_compile_in_the_background() {
    let mut runtime = V8Runtime::new(Node::document(Vec::new()));
    runtime.execute(ADD).unwrap();
    runtime
        .execute(
            "WebAssembly.compile(add)
                 .then(it => WebAssembly.instantiate(it))
                 .then(it => log.push(it.exports.add(2, 3)))
                 .then(() => WebAssembly.instantiate(add))
                 .then(it => log.push(it.instance.exports.add(3, 4)))
                 .then(() => WebAssembly.compile(new Uint8Array([1, 2, 3])))
                 .catch(e => log.push(e.name));",
        )
        .unwrap();
    assert_eq!(log(&mut runtime, 3), "5,7,CompileError");
}

#[test]
fn a_page_can_go_away_while_its_modules_compile() {
    for _ in 0..20 {
        let mut runtime = V8Runtime::new(Node::document(Vec::new()));
        runtime.execute(ADD).unwrap();
        runtime
            .execute("for (let i = 0; i < 20; i++) WebAssembly.compile(add);")
            .unwrap();
    }
}
