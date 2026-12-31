use super::blank_dom;
use crate::js_engine::EventLoopScheduler;
use crate::js_v8::V8Runtime;

fn run(runtime: &mut V8Runtime, script: &str) {
    runtime.eval_to_string(script).expect("script runs");
}

fn turns(runtime: &mut V8Runtime, count: u32) {
    for _ in 0..count {
        runtime.tick(crate::clock::now());
    }
}

/// React waits for data this way: it posts itself a message to look again.
#[test]
fn a_page_that_keeps_posting_messages_lets_other_tasks_run() {
    let mut runtime = V8Runtime::new(blank_dom());
    run(
        &mut runtime,
        "var rounds = 0, arrived = false;
         const channel = new MessageChannel();
         channel.port1.onmessage = () => {
             if (!arrived && ++rounds < 1000) channel.port2.postMessage(null);
         };
         channel.port2.postMessage(null);
         setTimeout(() => arrived = true, 0);",
    );
    assert_eq!(runtime.eval_to_string("rounds"), Ok("0".into()));
    let soon = crate::clock::now() + std::time::Duration::from_millis(20);
    for _ in 0..5 {
        runtime.tick(soon);
    }
    assert_eq!(
        runtime.eval_to_string("arrived && rounds < 10"),
        Ok("true".into())
    );
}

#[test]
fn messages_are_copies_and_come_in_order() {
    let mut runtime = V8Runtime::new(blank_dom());
    run(
        &mut runtime,
        "var log = [];
         const { port1, port2 } = new MessageChannel();
         port1.addEventListener('message', e => log.push('listener ' + e.data.n));
         port1.onmessage = e => {
             log.push(['handler', e.data.n, e.target === port1, e.isTrusted, e.origin === '',
                 e.source, e.ports.length].join(' '));
             Promise.resolve().then(() => log.push('microtask'));
         };
         const data = { n: 1 };
         port2.postMessage(data);
         data.n = 2;
         port2.postMessage(data);
         port2.close();
         log.push('sent');",
    );
    turns(&mut runtime, 2);
    assert_eq!(
        runtime.eval_to_string("log.join('|')"),
        Ok(
            "sent|listener 1|handler 1 true true true  0|microtask|listener 2|\
             handler 2 true true true  0|microtask"
                .into()
        )
    );
}

#[test]
fn a_port_keeps_its_messages_until_it_is_started() {
    let mut runtime = V8Runtime::new(blank_dom());
    run(
        &mut runtime,
        "var log = [];
         const { port1, port2 } = new MessageChannel();
         port1.addEventListener('message', e => log.push(e.data));
         port2.postMessage('early');",
    );
    turns(&mut runtime, 2);
    assert_eq!(runtime.eval_to_string("log.join()"), Ok(String::new()));
    run(&mut runtime, "port1.start(); port2.postMessage('late');");
    turns(&mut runtime, 1);
    assert_eq!(
        runtime.eval_to_string("log.join()"),
        Ok("early,late".into())
    );
    run(
        &mut runtime,
        "port1.close(); port2.postMessage('to a closed port'); port1.postMessage('from one');",
    );
    turns(&mut runtime, 2);
    assert_eq!(
        runtime.eval_to_string("log.join()"),
        Ok("early,late".into())
    );
}

#[test]
fn ports_move_to_other_windows_with_their_messages() {
    let mut runtime = V8Runtime::new(blank_dom());
    run(
        &mut runtime,
        "var log = [];
         const frame = document.createElement('iframe');
         document.body.appendChild(frame);
         const child = frame.contentWindow;
         child.eval(`window.onmessage = e => {
             const port = e.ports[0];
             port.onmessage = e => port.postMessage(e.data + ' back');
             window.isOwn = port instanceof MessagePort;
         }`);
         const { port1, port2 } = new MessageChannel();
         port1.onmessage = e => log.push(e.data);
         port1.postMessage('before');
         child.postMessage('take it', '*', [port2]);
         port1.postMessage('after');",
    );
    turns(&mut runtime, 5);
    assert_eq!(
        runtime.eval_to_string("[child.isOwn, port2 instanceof MessagePort, ...log].join()"),
        Ok("true,true,before back,after back".into())
    );
    assert_eq!(
        runtime.eval_to_string(
            "const attempt = f => { try { f(); return 'fine'; } catch (e) { return e.name; } };
             const other = new MessageChannel();
             [() => port1.postMessage('gone already', [port2]),
              () => port1.postMessage('itself', [port1]),
              () => port1.postMessage('twice', { transfer: [other.port1, other.port1] }),
              () => port1.postMessage(other.port1),
              () => port1.postMessage(() => {}),
              () => port1.postMessage(),
              () => port1.postMessage('null', null),
              () => MessageChannel(),
              () => new MessagePort(),
              () => MessagePort.prototype.postMessage.call({}, 1),
              () => port1.postMessage('moves', [other.port1])].map(attempt).join()"
        ),
        Ok(
            "DataCloneError,DataCloneError,DataCloneError,DataCloneError,DataCloneError,TypeError,\
             fine,TypeError,TypeError,TypeError,fine"
                .into()
        )
    );
}
