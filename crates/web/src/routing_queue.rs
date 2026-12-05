use std::collections::VecDeque;

pub(crate) const MAX_ROUTING_QUEUE: usize = 32;
pub(crate) const XHTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";
pub(crate) const ROUTE_SCRIPT_TYPE: &str = "application/x-glory-route";

pub(crate) fn extract_route_script_payload<'a>(
    namespace: Option<&str>,
    local_name: &str,
    script_type: Option<&str>,
    text_content: Option<&'a str>,
) -> Option<&'a str> {
    if namespace != Some(XHTML_NAMESPACE)
        || local_name != "script"
        || script_type != Some(ROUTE_SCRIPT_TYPE)
    {
        return None;
    }
    text_content
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RoutingInput<L> {
    Observed,
    Push(L),
    Wake,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnqueueOutcome {
    Enqueued,
    Coalesced,
    Busy,
}

pub(crate) fn enqueue_routing_input<L>(
    queue: &mut VecDeque<RoutingInput<L>>,
    input: RoutingInput<L>,
) -> EnqueueOutcome {
    match (&input, queue.back_mut()) {
        (RoutingInput::Wake, Some(_)) => return EnqueueOutcome::Coalesced,
        (RoutingInput::Observed, Some(RoutingInput::Observed)) => {
            return EnqueueOutcome::Coalesced;
        }
        (RoutingInput::Observed | RoutingInput::Push(_), Some(last @ RoutingInput::Wake)) => {
            *last = input;
            return EnqueueOutcome::Coalesced;
        }
        _ => {}
    }
    if queue.len() >= MAX_ROUTING_QUEUE {
        return EnqueueOutcome::Busy;
    }
    queue.push_back(input);
    EnqueueOutcome::Enqueued
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_observed_and_wake_bursts_coalesce_without_overflowing_queue() {
        let mut queue = VecDeque::new();
        assert_eq!(
            enqueue_routing_input::<&str>(&mut queue, RoutingInput::Wake),
            EnqueueOutcome::Enqueued
        );
        assert_eq!(
            enqueue_routing_input(&mut queue, RoutingInput::Wake),
            EnqueueOutcome::Coalesced
        );
        assert_eq!(queue.len(), 1);

        // An Observed navigation upgrades a trailing Wake in place, and a large
        // background-tab popstate burst stays a single Observed item.
        for _ in 0..128 {
            let outcome = enqueue_routing_input(&mut queue, RoutingInput::Observed);
            assert_eq!(outcome, EnqueueOutcome::Coalesced);
        }
        assert_eq!(
            queue.iter().cloned().collect::<Vec<_>>(),
            vec![RoutingInput::Observed]
        );
    }

    #[test]
    fn distinct_pushes_remain_ordered_and_bounded_while_trailing_observed_coalesces_at_capacity() {
        let mut queue = VecDeque::new();
        for index in 0..(MAX_ROUTING_QUEUE - 1) {
            assert_eq!(
                enqueue_routing_input(&mut queue, RoutingInput::Push(index)),
                EnqueueOutcome::Enqueued
            );
        }
        assert_eq!(
            enqueue_routing_input(&mut queue, RoutingInput::Observed),
            EnqueueOutcome::Enqueued
        );
        assert_eq!(queue.len(), MAX_ROUTING_QUEUE);

        // Additional trailing Observed or Wake notifications coalesce even at capacity.
        assert_eq!(
            enqueue_routing_input(&mut queue, RoutingInput::Observed),
            EnqueueOutcome::Coalesced
        );
        assert_eq!(
            enqueue_routing_input(&mut queue, RoutingInput::Wake),
            EnqueueOutcome::Coalesced
        );
        // A distinct Push beyond MAX_ROUTING_QUEUE still reports Busy.
        assert_eq!(
            enqueue_routing_input(&mut queue, RoutingInput::Push(999)),
            EnqueueOutcome::Busy
        );
        assert_eq!(queue.len(), MAX_ROUTING_QUEUE);
    }

    #[test]
    fn route_script_payload_requires_xhtml_script_with_glory_route_mime() {
        assert_eq!(
            extract_route_script_payload(
                Some(XHTML_NAMESPACE),
                "script",
                Some(ROUTE_SCRIPT_TYPE),
                Some("glory-routing/2\n0123456789abcdef\n/"),
            ),
            Some("glory-routing/2\n0123456789abcdef\n/")
        );
        assert_eq!(
            extract_route_script_payload(
                Some("http://www.w3.org/2000/svg"),
                "script",
                Some(ROUTE_SCRIPT_TYPE),
                Some("payload"),
            ),
            None
        );
        assert_eq!(
            extract_route_script_payload(
                Some(XHTML_NAMESPACE),
                "div",
                Some(ROUTE_SCRIPT_TYPE),
                Some("payload"),
            ),
            None
        );
        assert_eq!(
            extract_route_script_payload(
                Some(XHTML_NAMESPACE),
                "script",
                Some("application/json"),
                Some("payload"),
            ),
            None
        );
        assert_eq!(
            extract_route_script_payload(
                Some(XHTML_NAMESPACE),
                "script",
                Some(ROUTE_SCRIPT_TYPE),
                None,
            ),
            None
        );
    }
}
