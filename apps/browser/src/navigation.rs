use apace_traits::net::{Request, Url};

pub(crate) const HOME: &str = "about:newtab";

pub(crate) fn address_request(input: &str) -> Option<Request> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    if let Ok(url) = Url::parse(input) {
        return allowed(&url).then(|| Request::get(url));
    }
    if input.contains('.')
        && !input.chars().any(char::is_whitespace)
        && let Ok(url) = Url::parse(&format!("https://{input}"))
    {
        return Some(Request::get(url));
    }
    let mut url = Url::parse("https://html.duckduckgo.com/html/").expect("search URL");
    url.query_pairs_mut().append_pair("q", input);
    Some(Request::get(url))
}

pub(crate) fn allowed(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https" | "about")
}

pub(crate) struct History {
    entries: Vec<Request>,
    current: usize,
}

impl History {
    pub(crate) fn new(request: Request) -> Self {
        Self {
            entries: vec![request],
            current: 0,
        }
    }

    pub(crate) fn request(&self) -> &Request {
        &self.entries[self.current]
    }

    pub(crate) fn navigate(&mut self, request: Request) {
        self.entries.truncate(self.current + 1);
        self.entries.push(request);
        self.current += 1;
    }

    pub(crate) fn has_back(&self) -> bool {
        self.current > 0
    }

    pub(crate) fn has_forward(&self) -> bool {
        self.current + 1 < self.entries.len()
    }

    pub(crate) fn back(&mut self) -> bool {
        if !self.has_back() {
            return false;
        }
        self.current -= 1;
        true
    }

    pub(crate) fn forward(&mut self) -> bool {
        if !self.has_forward() {
            return false;
        }
        self.current += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_to_a_new_page_discards_only_forward_history() {
        let mut history = History::new(address_request("about:newtab").unwrap());
        history.navigate(address_request("a.test").unwrap());
        history.navigate(address_request("b.test").unwrap());
        assert!(history.back());
        assert!(history.has_forward());
        history.navigate(address_request("c.test").unwrap());
        assert!(!history.forward());
        assert!(history.back());
        assert_eq!(history.request().url.as_str(), "https://a.test/");
    }

    #[test]
    fn addresses_and_search_terms_are_distinct() {
        assert!(address_request("   ").is_none());
        assert!(address_request("javascript:alert(1)").is_none());
        assert_eq!(
            address_request("example.test").unwrap().url.as_str(),
            "https://example.test/"
        );
        let query = address_request("two words & more").unwrap().url;
        assert_eq!(query.query_pairs().next().unwrap().1, "two words & more");
    }
}
