### xHCI configuration descriptors

- Wrap the endpoint-zero transfer ring with a Link TRB and cycle toggle,
  including control transfers that span the link.
- Account for the short-packet residual and wait for the control status
  stage before reading the received bytes.
- Read and validate the first USB configuration, limit wTotalLength to
  1024 bytes and report boot keyboard and mouse interface candidates.
