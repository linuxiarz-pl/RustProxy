pub async fn apply_rewrites(
    compiled: Option<&Compiled>,
    service: &CompiledService,
    method: &Method,
    headers: &HeaderMap,
    uri: &Uri,
    context: &RequestContext,
    initial_path: &str,
    initial_query: Option<&str>,
) -> Result<RewriteOutcome> {
    let Some(compiled) = compiled else {
        return Ok(RewriteOutcome::Internal {
            path: initial_path.to_owned(),
            query: initial_query.map(str::to_owned),
        });
    };
    let mut path = initial_path.to_owned();
    let mut query = initial_query.map(str::to_owned);
    let mut exhausted = false;
    for pass in 0..8 {
        let scopes = matching_scopes(compiled, &path);
        let mut changed = false;
        let mut end = false;
        'scope: for scope in scopes {
            // Apache mod_alias Redirect / RedirectMatch, independently of RewriteEngine.
            for rule in &scope.redirects {
                let tail = match &rule.matcher {
                    RedirectMatcher::Prefix(prefix) => {
                        if path == *prefix { Some("") }
                        else if prefix.ends_with('/') && path.starts_with(prefix) {
                            Some(&path[prefix.len()..])
                        } else { path.strip_prefix(prefix).filter(|tail| tail.starts_with('/')) }
                    }
                    RedirectMatcher::Regex(_) => None,
                };
                let target = match (&rule.matcher, rule.replacement.as_deref()) {
                    (RedirectMatcher::Prefix(_), None) => tail.map(|_| String::new()),
                    (RedirectMatcher::Regex(regex), None) => regex.is_match(&path).then(String::new),
                    (RedirectMatcher::Prefix(_), Some(base)) => tail.map(|tail| format!("{base}{tail}")),
                    (RedirectMatcher::Regex(regex), Some(base)) => regex.captures(&path).map(|captures| {
                        let mut target = String::new();
                        captures.expand(base, &mut target);
                        target
                    }),
                };
                if let Some(mut target) = target {
                    if rule.replacement.is_none() {
                        return Ok(RewriteOutcome::Status(rule.status));
                    }
                    ensure!((target.starts_with('/') && !target.starts_with("//"))
                        || target.starts_with("http://") || target.starts_with("https://"),
                        "unsafe .htaccess Redirect expansion");
                    ensure!(!target.contains('\\') && !target.contains('\r') && !target.contains('\n'),
                        "unsafe .htaccess Redirect expansion");
                    if let Some(query) = query.as_deref().filter(|q| !q.is_empty()) {
                        if !target.contains('?') { target.push('?'); target.push_str(query); }
                    }
                    return Ok(RewriteOutcome::Redirect(redirect_response(rule.status, &target)?));
                }
            }
            for rule in &scope.rewrites {
                let relative = scope_relative_path(scope, &path);
                if !rule.pattern.is_match(&relative) {
                    continue;
                }
                let (conditions_ok, condition_captures) = conditions_match(
                    rule,
                    service,
                    method,
                    headers,
                    &path,
                    query.as_deref(),
                    uri,
                    context,
                )
                .await;
                if !conditions_ok {
                    continue;
                }
                let Some(captures) = rule.pattern.captures(&relative) else {
                    continue;
                };
                if rule.forbidden {
                    return Ok(RewriteOutcome::Forbidden);
                }
                let replacement = replacement_with_captures(rule, &captures, &condition_captures);
                if replacement != "-" {
                    let (replacement_path, replacement_query) =
                        if let Some((target, query_part)) = replacement.split_once('?') {
                            (target, Some(query_part.to_owned()))
                        } else {
                            (replacement.as_str(), None)
                        };
                    let target = if rule.redirect.is_some()
                        && (replacement_path.starts_with("http://")
                            || replacement_path.starts_with("https://"))
                    {
                        replacement_path.to_owned()
                    } else {
                        scoped_target(scope, replacement_path)
                    };
                    let next_query = if rule.qsa {
                        match (replacement_query, query.clone()) {
                            (Some(new), Some(old)) if !new.is_empty() && !old.is_empty() => {
                                Some(format!("{new}&{old}"))
                            }
                            (Some(new), _) => Some(new),
                            (None, old) => old,
                        }
                    } else {
                        replacement_query.or_else(|| query.clone())
                    };
                    if let Some(status) = rule.redirect {
                        let mut location = target;
                        if let Some(query) = next_query.filter(|q| !q.is_empty()) {
                            location.push('?');
                            location.push_str(&query);
                        }
                        return Ok(RewriteOutcome::Redirect(redirect_response(
                            status, &location,
                        )?));
                    }
                    ensure!(
                        target.starts_with('/'),
                        ".htaccess internal rewrite must stay on an absolute local path"
                    );
                    if target != path || next_query != query {
                        changed = true;
                        path = target;
                        query = next_query;
                    }
                }
                if rule.end {
                    end = true;
                    break 'scope;
                }
                if rule.last {
                    break 'scope;
                }
            }
        }
        if end || !changed {
            break;
        }
        if pass == 7 {
            exhausted = true;
        }
    }
    ensure!(
        !exhausted,
        ".htaccess rewrite exceeded the 8-pass safety limit"
    );
    Ok(RewriteOutcome::Internal { path, query })
}
