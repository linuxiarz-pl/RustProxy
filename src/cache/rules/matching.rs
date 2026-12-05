#[derive(Debug, Clone)]
pub struct RuleRequest {
    pub host: String,
    pub path: String,
    pub query: Option<String>,
    pub method: Method,
    pub headers: HeaderMap,
    pub client_ip: Option<std::net::IpAddr>,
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
    fn values<'a>(
        &self,
        request: &'a RuleRequest,
        response: Option<(StatusCode, &'a HeaderMap)>,
    ) -> Vec<std::borrow::Cow<'a, str>> {
        use std::borrow::Cow;
        let name = self.name.as_deref().unwrap_or("");
        match self.field {
            ConditionField::Host => vec![Cow::Owned(request.host.to_ascii_lowercase())],
            ConditionField::Url => vec![match &request.query {
                Some(query) => Cow::Owned(format!("{}?{}", request.path, query)),
                None => Cow::Borrowed(request.path.as_str()),
            }],
            ConditionField::Path => vec![Cow::Borrowed(request.path.as_str())],
            ConditionField::Extension => {
                let last = request.path.rsplit('/').next().unwrap_or("");
                vec![Cow::Owned(
                    last.rsplit_once('.')
                        .map(|(_, ext)| ext.to_ascii_lowercase())
                        .unwrap_or_default(),
                )]
            }
            ConditionField::Method => {
                vec![Cow::Owned(request.method.as_str().to_ascii_lowercase())]
            }
            ConditionField::Query => request
                .query
                .as_deref()
                .map(|query| {
                    query_pairs(query)
                        .filter(|(key, _)| query_name_matches(name, key))
                        .map(|(_, value)| Cow::Borrowed(value))
                        .collect()
                })
                .unwrap_or_default(),
            ConditionField::Header => self
                .header
                .as_ref()
                .map(|header| {
                    if header.as_str() == http::header::COOKIE.as_str() {
                        let mut parts = Vec::new();
                        for value in request.headers.get_all(header).iter() {
                            match value.to_str() {
                                Ok(text) => parts.push(text),
                                Err(_) => return vec![Cow::Borrowed("")],
                            }
                        }
                        return if parts.is_empty() {
                            Vec::new()
                        } else {
                            vec![Cow::Owned(parts.join("; "))]
                        };
                    }
                    request
                        .headers
                        .get_all(header)
                        .iter()
                        .filter_map(|v| v.to_str().ok())
                        .map(Cow::Borrowed)
                        .collect()
                })
                .unwrap_or_default(),
            ConditionField::Cookie => cookie_values(&request.headers)
                .filter(|(key, _)| *key == name)
                .map(|(_, value)| Cow::Borrowed(value))
                .collect(),
            ConditionField::ClientIp => request
                .client_ip
                .map(|ip| vec![Cow::Owned(ip.to_string())])
                .unwrap_or_default(),
            ConditionField::Status => response
                .map(|(status, _)| vec![Cow::Owned(status.as_u16().to_string())])
                .unwrap_or_default(),
            ConditionField::ContentType => response
                .and_then(|(_, headers)| headers.get(http::header::CONTENT_TYPE))
                .and_then(|value| value.to_str().ok())
                .map(|value| {
                    vec![Cow::Owned(
                        value
                            .split(';')
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_ascii_lowercase(),
                    )]
                })
                .unwrap_or_default(),
            ConditionField::ResponseHeader => match (response, self.header.as_ref()) {
                (Some((_, headers)), Some(header)) => headers
                    .get_all(header)
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .map(Cow::Borrowed)
                    .collect(),
                _ => Vec::new(),
            },
        }
    }
    fn matches(&self, request: &RuleRequest, response: Option<(StatusCode, &HeaderMap)>) -> bool {
        let values = self.values(request, response);
        let found = match self.matcher {
            Matcher::Exists => !values.is_empty(),
            _ => values.iter().any(|value| self.matcher.test(value)),
        };
        found != self.negate
    }
}

impl CompiledRule {
    fn matches_with_flow<'a>(
        &'a self,
        request: &RuleRequest,
        response: Option<(StatusCode, &HeaderMap)>,
        choices: &mut VclChoices<'a>,
    ) -> bool {
        let Some(flow) = &self.vcl_flow else {
            return self.matches(request, response);
        };
        if !flow.guards.iter().all(|guard| {
            choices.get(&(self.origin, flow.group.as_str(), guard.entry))
                == Some(&Some(guard.branch))
        }) {
            return false;
        }
        if !flow.branches.is_empty() {
            let selected = flow
                .branches
                .iter()
                .position(|branch| {
                    branch.iter().any(|clause| {
                        clause
                            .iter()
                            .all(|condition| condition.matches(request, response))
                    })
                })
                .map(|branch| branch as u16);
            choices.insert((self.origin, flow.group.as_str(), flow.index), selected);
            return false;
        }
        self.matches(request, response)
    }

    fn matches(&self, request: &RuleRequest, response: Option<(StatusCode, &HeaderMap)>) -> bool {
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
