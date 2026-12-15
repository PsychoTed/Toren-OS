// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui_proto::{
    ClientEvent, ClientMessage, CompositorEvent, Damage, Rejection,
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
