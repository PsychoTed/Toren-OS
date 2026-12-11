### GUI: separate the control protocol directions
- Reject GUI messages received from the wrong endpoint role (GUI-008).
- Keep peer loss and reconnection outside the GUI wire protocol (GUI-009).
- Validate the startup block length before constructing a slice and keep it within one page (GUI-010).
