// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui_proto::{
    ClientEvent, ClientMessage, CompositorEvent, Damage, PointerShape, Rejection, SizeSpec,
    WindowAction, WindowState,
    control::{Request, Session},
};

#[test]
fn startup_advances_only_when_each_reply_is_delivered() {
    let mut session = Session::new(0, 192, 80).unwrap();
    let request = |generation, event| Some(ClientMessage { generation, event });
    fn reply(
        session: &Session,
        request: Option<ClientMessage>,
    ) -> toren_gui_proto::CompositorMessage {
        match session.route(request) {
            Request::Reply(reply) => reply,
            action => panic!("expected immediate reply, got {action:?}"),
        }
    }

    let connect = request(0, ClientEvent::Connect);
    let next = request(0, ClientEvent::NextEvent);

    assert_eq!(
        reply(&session, None).event,
        CompositorEvent::Rejected(Rejection::Malformed)
    );
    assert_eq!(
        reply(&session, next).event,
        CompositorEvent::Rejected(Rejection::Session)
    );
    let response = reply(&session, connect);
    assert_eq!(response.event, CompositorEvent::Connected);
    assert_eq!(reply(&session, connect), response);
    session.delivered(response);

    assert_eq!(
        reply(&session, request(1, ClientEvent::NextEvent)).event,
        CompositorEvent::Rejected(Rejection::Session)
    );
    let response = reply(&session, next);
    assert_eq!(
        response.event,
        CompositorEvent::Configure {
            width: 192,
            height: 80,
            serial: 0,
            state: toren_gui_proto::WindowState::Normal,
            scale: 100,
        }
    );
    assert_eq!(reply(&session, next), response);
    session.delivered(response);

    let response = reply(&session, next);
    assert_eq!(response.event, CompositorEvent::DrawNext);
    session.delivered(response);
    assert_eq!(session.route(next), Request::Poll);
    session.delivered(session.response(CompositorEvent::Released { frame: 1 }));
    assert_eq!(session.route(next), Request::Poll);
    let submit = request(
        0,
        ClientEvent::Submit {
            frame: 1,
            buffer: 1,
            configure_serial: 0,
            damage: Damage {
                x: 0,
                y: 0,
                width: 192,
                height: 80,
            },
        },
    );
    assert_eq!(
        session.route(submit),
        Request::Submit {
            frame: 1,
            buffer: 1,
            configure_serial: 0,
            damage: Damage {
                x: 0,
                y: 0,
                width: 192,
                height: 80
            },
        }
    );
}

#[test]
fn a_size_request_before_the_first_configure_sets_its_size() {
    let mut session = Session::new(4, 192, 80).unwrap();
    let request = |event| {
        Some(ClientMessage {
            generation: 4,
            event,
        })
    };
    let size = request(ClientEvent::RequestSize(SizeSpec::DEFAULT));
    let state = request(ClientEvent::RequestState(WindowState::Maximized));

    // Not before Connect.
    assert_eq!(
        session.route(size),
        Request::Reply(session.response(CompositorEvent::Rejected(Rejection::Session)))
    );
    session.delivered(session.response(CompositorEvent::Connected));
    assert_eq!(session.route(size), Request::RequestSize(SizeSpec::DEFAULT));
    // A state request needs a configured window.
    assert_eq!(
        session.route(state),
        Request::Reply(session.response(CompositorEvent::Rejected(Rejection::Session)))
    );
    session.set_size(600, 400);
    session.set_size(0, 400);
    let Request::Reply(configure) = session.route(request(ClientEvent::NextEvent)) else {
        panic!("expected configure");
    };
    assert_eq!(
        configure.event,
        CompositorEvent::Configure {
            width: 600,
            height: 400,
            serial: 0,
            state: WindowState::Normal,
            scale: 100,
        }
    );
    session.delivered(configure);
    session.set_size(1, 1);
    session.delivered(session.response(CompositorEvent::DrawNext));
    assert!(session.ready());
    assert_eq!(session.route(size), Request::RequestSize(SizeSpec::DEFAULT));
    assert_eq!(
        session.route(state),
        Request::RequestState(WindowState::Maximized)
    );
    assert_eq!(
        session.route(request(ClientEvent::RequestAction(WindowAction::Move))),
        Request::RequestAction(WindowAction::Move)
    );
    assert_eq!(
        session.route(request(ClientEvent::SetPointer(PointerShape::Hand))),
        Request::SetPointer(PointerShape::Hand)
    );
}
