## MODIFIED Requirements

### Requirement: Billable use is counted once
The platform SHALL record billable use in the plane that serves the work and transfer it to the billing ledger over an authenticated, ordered stream. Each transferred batch MUST carry its source and offset, and the ledger MUST apply a batch at most once. Each batch and its source offset MUST survive or disappear together. A machine failure MAY lose the newest local usage, log and enforcement records. After that failure the local producers MUST start fresh source streams. Transfer MUST NOT fail or delay the customer request that produced the use: buffering is bounded and non-blocking, and use shed under pressure MUST be counted and detectable rather than silently lost.

#### Scenario: A batch is delivered twice
- **WHEN** a usage batch is delivered again after an ambiguous failure with the original batch still present
- **THEN** the ledger totals are unchanged and the batch is reported as already applied

#### Scenario: The ledger store is unavailable
- **WHEN** usage cannot be transferred because the ledger store is unreachable
- **THEN** the requests that produced the use still succeed and buffered use transfers once the store returns

#### Scenario: Use is lost under pressure
- **WHEN** the bounded buffer sheds records or a plane crashes with use still buffered
- **THEN** the loss is counted, and a material divergence between the ledger and enforcement's counters raises an alert instead of passing unnoticed
