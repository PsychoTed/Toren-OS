### Linux programs: network

- A Linux program with two or more open network connections can start other processes. Each attempt gave `fork() failed: Resource temporarily unavailable`, because the capabilities for the connections all had the same name, which the kernel refuses. Firefox was left without any page when it happened at its start.
