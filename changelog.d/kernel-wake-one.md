### A signal wakes one waiting thread, not all of them

- When several threads waited for the same notification, a signal woke all of them, though only the first could get it. The others found nothing and slept again. The
  lock that a Linux program's threads share is such a notification, so in Firefox, while it showed a film, 4,700 signals per second woke 17,000 threads. Now a signal wakes the one
  that has waited the longest, and a thread that leaves while a signal is on its way passes it on.
