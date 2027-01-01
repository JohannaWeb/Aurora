use std::cell::RefCell;
use std::rc::Rc;

use super::V8Runtime;
use crate::blitz_document::BlitzDocument;
use crate::html::Parser;
use crate::identity::{Capabilities, Identity, IdentityKind};
use crate::js_engine::NavigationHost;

#[path = "../rendering_tests/mod.rs"]
mod rendering_tests;

mod attr_nodes;
mod attribute_namespaces;
mod basics_and_timers;
mod ce_form_associated;
mod ce_native_reactions;
mod ce_native_upgrade;
mod ce_registry_and_lifecycle;
mod ce_stamping_and_polymer;
mod cross_window_receivers;
mod css_animations;
mod document_tree;
mod dom_implementation;
mod dom_mutations_and_templates;
mod dom_nodes_and_integrity;
mod dom_queries_and_traversal;
mod element_metrics;
mod element_names;
mod elements_svg_and_metrics;
mod encoding_and_postmessage;
mod event_shape;
mod fetch_and_xhr_binary_and_abort;
mod fetch_and_xhr_headers;
mod fetch_streaming;
mod forms;
mod frame_order;
mod frame_sandbox;
mod frames_and_prototypes;
mod function_source;
mod image_members;
mod inline_handlers;
mod inline_inserted_scripts;
mod input_activation_and_handlers;
mod input_focus_and_forms;
mod input_pointer_move;
mod layout_and_shadow_dom;
mod legacy_event_init;
mod live_collections;
#[cfg(feature = "media-ffmpeg")]
mod media_buffering;
mod media_devices;
#[cfg(feature = "media-ffmpeg")]
mod media_direct;
#[cfg(feature = "media-ffmpeg")]
mod media_element;
mod media_playback_and_fullscreen;
mod media_source;
mod message_ports;
mod namespace_lookup;
mod navigation_and_history;
mod navigation_targets;
mod navigator;
mod navigator_beacon;
mod observers_and_events;
mod parser_frames;
mod permissions;
mod reflected_attributes;
mod resources_image_and_link;
mod shady_compat;
mod storage_url_and_document;
mod subtle_crypto;
mod text_fields;
mod timer_budget;
mod uncaught_exceptions;
mod unhandled_rejections;
mod user_activation;
mod web_assembly;
mod web_headers;
mod web_request;
mod web_url;
mod window_name;
mod window_named_access;
mod window_tree;
mod workers;

fn blank_dom() -> crate::dom::NodePtr {
    Parser::new("<html><body></body></html>").parse_document()
}

/// An empty page of the server at that local port.
fn page_on(port: u16) -> V8Runtime {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url(&format!("http://127.0.0.1:{port}/"));
    runtime
}

fn test_identity() -> Identity {
    Identity::new(
        "did:aurora:test",
        "Aurora Test",
        IdentityKind::Agent,
        Capabilities::all(),
    )
}

/// Serves `requests` HTTP requests on a local port, answering each with the
/// hex of the request body it received.
fn spawn_body_echo_server(requests: usize) -> u16 {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(requests) {
            let mut stream = stream.expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("header");
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().expect("length");
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("body");
            let hex: String = body.iter().map(|b| format!("{b:02x}")).collect();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{hex}",
                hex.len()
            )
            .expect("respond");
        }
    });
    port
}

/// Serves `requests` HTTP requests with a fixed raw byte body and content-type,
/// for pages of any origin.
fn spawn_binary_response_server(
    requests: usize,
    content_type: &'static str,
    payload: Vec<u8>,
) -> u16 {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(requests) {
            let mut stream = stream.expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("header");
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\naccess-control-allow-origin: *\r\nconnection: close\r\n\r\n",
                payload.len()
            )
            .expect("respond headers");
            stream.write_all(&payload).expect("respond body");
        }
    });
    port
}

fn runtime_with_render_doc(dom: crate::dom::NodePtr) -> V8Runtime {
    let identity = test_identity();
    let render_doc = BlitzDocument::try_from_dom(&dom, None, &identity, 800, 600)
        .expect("render document should build");
    V8Runtime::with_render_document(dom, Some(Rc::new(RefCell::new(render_doc))))
}
