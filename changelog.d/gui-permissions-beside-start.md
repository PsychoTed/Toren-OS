### GUI: an app's permissions beside the start button (ADR-0070)

- The padlock that opens an app's Permissions page is no longer in its title bar but beside the start button, with the name of the app that has the focus. The desktop draws it, so it is there for apps that draw their own title bar too, and no app can imitate or hide it. It follows the start button when that is moved.
