### Wi-Fi: the list of networks and the connection come sooner
- The Linux guest listens for networks once on its own when it has the card, without sending anything. The list is there when the panel is opened.
- After the password it looks for the network only on the channels where it was heard. Before, it listened on all channels again if typing the password took more than five seconds. In QEMU joining went from 4 seconds to less than half a second.
- A card that has just appeared, and a connection that has just been made, are noticed within 0.1 seconds instead of up to one.
