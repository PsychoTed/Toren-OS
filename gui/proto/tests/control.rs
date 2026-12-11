// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui_proto::{
    ClientEvent, ClientMessage, CompositorEvent, Damage, Rejection, control::Session,
};

#[test]
fn startup_advances_only_when_each_reply_is_delivered() {
    let mut session = Session::new(0, 192, 80).unwrap();
    let request = |generation, event| Some(ClientMessage { generation, event });
    let connect = request(0, ClientEvent::Connect);
    let next = request(0, ClientEvent::NextEvent);

    assert_eq!(
        session.reply(None).event,
        CompositorEvent::Rejected(Rejection::Malformed)
    );
    assert_eq!(
        session.reply(next).event,
        CompositorEvent::Rejected(Rejection::Session)
    );
    let reply = session.reply(connect);
    assert_eq!(reply.event, CompositorEvent::Connected);
    assert_eq!(session.reply(connect), reply);
    session.delivered(reply);

    assert_eq!(
        session.reply(request(1, ClientEvent::NextEvent)).event,
        CompositorEvent::Rejected(Rejection::Session)
    );
    let reply = session.reply(next);
    assert_eq!(
        reply.event,
        CompositorEvent::Configure {
            width: 192,
            height: 80
        }
    );
    assert_eq!(session.reply(next), reply);
    session.delivered(reply);

    let reply = session.reply(next);
    assert_eq!(reply.event, CompositorEvent::DrawNext);
    session.delivered(reply);
    assert_eq!(
        session.reply(next).event,
        CompositorEvent::Rejected(Rejection::NoEvent)
    );
    let submit = request(
        0,
        ClientEvent::Submit {
            frame: 1,
            buffer: 1,
            damage: Damage {
                x: 0,
                y: 0,
                width: 192,
                height: 80,
            },
        },
    );
    assert_eq!(
        session.reply(submit).event,
        CompositorEvent::Rejected(Rejection::PixelTransportUnavailable)
    );
}
