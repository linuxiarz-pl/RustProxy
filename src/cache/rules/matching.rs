#[derive(Debug, Clone)]
pub struct RuleRequest {
    pub host: String,
    pub path: String,
    pub query: Option<String>,
    pub method: Method,
    pub headers: HeaderMap,
    pub client_ip: Option<std::net::IpAddr>,
}

impl RuleRequest {
    pub fn view(&self) -> RuleView<'_> {
        RuleView {
            host: &self.host,
            path: &self.path,
            query: self.query.as_deref().map(std::borrow::Cow::Borrowed),
            method: &self.method,
            headers: std::borrow::Cow::Borrowed(&self.headers),
            client_ip: self.client_ip,
        }
    }
}

/// The request as the rules see it. Headers and query are copied when a rule changes them.
#[derive(Debug, Clone)]
pub struct RuleView<'a> {
    pub host: &'a str,
    pub path: &'a str,
    pub query: Option<std::borrow::Cow<'a, str>>,
    pub method: &'a Method,
    pub headers: std::borrow::Cow<'a, HeaderMap>,
    pub client_ip: Option<std::net::IpAddr>,
}

fn lowercase(text: &str) -> std::borrow::Cow<'_, str> {
    match text.bytes().any(|byte| byte.is_ascii_uppercase()) {
        true => text.to_ascii_lowercase().into(),
        false => text.into(),
    }
}

fn cookie_values(headers: &HeaderMap) -> impl Iterator<Item = (&str, &str)> {
    headers
        .get_all(http::header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| {
            let pair = pair.trim();
            if pair.is_empty() {
                return None;
            }
            Some(pair.split_once('=').unwrap_or((pair, "")))
        })
}

fn query_pairs(query: &str) -> impl Iterator<Item = (&str, &str)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
}

fn query_name_matches(pattern: &str, name: &str) -> bool {
    if pattern.contains('*') {
        glob_match(&glob_parts(pattern), name)
    } else {
        pattern == name
    }
}

impl CompiledCondition {
    /// Whether any value of the field passes the test.
    fn found(&self, request: &RuleView, response: Option<(StatusCode, &HeaderMap)>) -> bool {
        let name = self.name.as_deref().unwrap_or("");
        let test = |value: &str| self.matcher.test(value);
        match self.field {
            ConditionField::Host => test(&lowercase(request.host)),
            ConditionField::Url => match &request.query {
                Some(query) => test(&format!("{}?{}", request.path, query)),
                None => test(request.path),
            },
            ConditionField::Path => test(request.path),
            ConditionField::Extension => {
                let last = request.path.rsplit('/').next().unwrap_or("");
                test(
                    &last
                        .rsplit_once('.')
                        .map(|(_, ext)| lowercase(ext))
                        .unwrap_or_default(),
                )
            }
            ConditionField::Method => match *request.method {
                Method::GET => test("get"),
                Method::HEAD => test("head"),
                Method::POST => test("post"),
                _ => test(&lowercase(request.method.as_str())),
            },
            ConditionField::Query => request.query.as_deref().is_some_and(|query| {
                query_pairs(query)
                    .filter(|(key, _)| query_name_matches(name, key))
                    .any(|(_, value)| test(value))
            }),
            ConditionField::Header => self.header.as_ref().is_some_and(|header| {
                let values = request.headers.get_all(header);
                if *header != http::header::COOKIE {
                    return values.iter().filter_map(|v| v.to_str().ok()).any(test);
                }
                // One logical field; an unreadable part makes all of it empty.
                let mut lines = values.iter().peekable();
                let Some(first) = lines.next() else {
                    return false;
                };
                let Ok(first) = first.to_str() else {
                    return test("");
                };
                if lines.peek().is_none() {
                    return test(first);
                }
                let mut joined = first.to_owned();
                for line in lines {
                    let Ok(line) = line.to_str() else {
                        return test("");
                    };
                    joined.push_str("; ");
                    joined.push_str(line);
                }
                test(&joined)
            }),
            ConditionField::Cookie => cookie_values(&request.headers)
                .filter(|(key, _)| *key == name)
                .any(|(_, value)| test(value)),
            ConditionField::ClientIp => request.client_ip.is_some_and(|ip| match &self.matcher {
                Matcher::Cidr(nets) => nets.iter().any(|net| net.contains(&ip)),
                _ => test(&ip.to_string()),
            }),
            ConditionField::Status => response.is_some_and(|(status, _)| match &self.matcher {
                Matcher::Status(ranges) => ranges
                    .iter()
                    .any(|(low, high)| (*low..=*high).contains(&status.as_u16())),
                _ => test(status.as_str()),
            }),
            ConditionField::ContentType => response
                .and_then(|(_, headers)| headers.get(http::header::CONTENT_TYPE))
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| {
                    test(&lowercase(value.split(';').next().unwrap_or("").trim()))
                }),
            ConditionField::ResponseHeader => match (response, self.header.as_ref()) {
                (Some((_, headers)), Some(header)) => headers
                    .get_all(header)
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .any(test),
                _ => false,
            },
        }
    }
    fn matches(&self, request: &RuleView, response: Option<(StatusCode, &HeaderMap)>) -> bool {
        self.found(request, response) != self.negate
    }
}

impl CompiledRule {
    fn matches_with_flow(
        &self,
        request: &RuleView,
        response: Option<(StatusCode, &HeaderMap)>,
        choices: &mut VclChoices,
    ) -> bool {
        let Some(flow) = &self.vcl_flow else {
            return self.matches(request, response);
        };
        if !flow
            .guards
            .iter()
            .zip(&flow.guard_slots)
            .all(|(guard, slot)| guard.branch != NO_BRANCH && choices[*slot] == guard.branch)
        {
            return false;
        }
        if !flow.branches.is_empty() {
            choices[flow.slot] = flow
                .branches
                .iter()
                .position(|branch| {
                    branch.iter().any(|clause| {
                        clause
                            .iter()
                            .all(|condition| condition.matches(request, response))
                    })
                })
                .map_or(NO_BRANCH, |branch| branch as u16);
            return false;
        }
        self.matches(request, response)
    }

    fn matches(&self, request: &RuleView, response: Option<(StatusCode, &HeaderMap)>) -> bool {
        if self.conditions.is_empty() {
            return true;
        }
        match self.match_mode {
            RuleMatch::All => self
                .conditions
                .iter()
                .all(|condition| condition.matches(request, response)),
            RuleMatch::Any => self
                .conditions
                .iter()
                .any(|condition| condition.matches(request, response)),
        }
    }
}
