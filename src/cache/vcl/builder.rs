#[derive(Debug, Clone, Serialize)]
pub struct VclImport {
    pub rules: Vec<Rule>,
    pub warnings: Vec<String>,
}

struct VclBuilder {
    rules: Vec<Rule>,
    warnings: Vec<String>,
    ids: HashSet<String>,
    group: String,
}

impl VclBuilder {
    fn push(
        &mut self,
        stage: RuleStage,
        guards: &[VclGuard],
        actions: Vec<RuleAction>,
        stop: bool,
        hash_stage: bool,
        line: usize,
        branches: Vec<VclBranch>,
    ) -> Option<u16> {
        if actions.is_empty() && !stop && branches.is_empty() {
            return None;
        }
        if self.rules.len() >= MAX_CACHE_RULES {
            self.warnings.push(format!(
                "line {line}: rule limit reached, remaining VCL was skipped"
            ));
            return None;
        }
        let condition_count: usize = self
            .rules
            .iter()
            .filter_map(|rule| rule.vcl_flow.as_ref())
            .flat_map(|flow| &flow.branches)
            .chain(branches.iter())
            .flat_map(|branch| &branch.any)
            .map(Vec::len)
            .sum();
        if condition_count > MAX_VCL_FLOW_CONDITIONS {
            self.warnings
                .push(format!("line {line}: VCL flow condition limit reached"));
            return None;
        }
        let base = format!("vcl-{}-{line}", stage.label());
        let mut id = base.clone();
        let mut suffix = 2;
        while !self.ids.insert(id.clone()) {
            id = format!("{base}-{suffix}");
            suffix += 1;
        }
        let index = self.rules.len() as u16;
        let marker = !branches.is_empty();
        let rule = Rule {
            id,
            name: format!(
                "VCL {}{} line {line}",
                if hash_stage {
                    "vcl_hash"
                } else {
                    match stage {
                        RuleStage::Request => "vcl_recv",
                        RuleStage::Response => "vcl_backend_response",
                        RuleStage::Deliver => "vcl_deliver",
                    }
                },
                if marker { " branch" } else { "" }
            ),
            enabled: true,
            stage,
            match_mode: RuleMatch::All,
            conditions: Vec::new(),
            actions,
            stop,
            hash_stage,
            vcl_flow: Some(VclFlow {
                version: 1,
                group: self.group.clone(),
                index,
                count: MAX_CACHE_RULES as u16,
                guards: guards.to_vec(),
                branches,
            }),
            vhosts: Vec::new(),
        };
        match compile_rule(&rule, RuleOrigin::Global, "") {
            Ok(_) => {
                self.rules.push(rule);
                Some(index)
            }
            Err(error) => {
                self.warnings.push(format!("line {line}: {error}"));
                None
            }
        }
    }

    fn skipped_statements(
        &mut self,
        stage: RuleStage,
        statements: &[VclStatement],
        hash_stage: bool,
    ) {
        for statement in statements {
            match statement {
                VclStatement::Simple(tokens, line) => {
                    let result = if !hash_stage
                        && matches!(tokens.first(), Some(VclToken::Ident(name)) if name == "hash_data")
                    {
                        Err("hash_data is only supported inside sub vcl_hash".to_owned())
                    } else {
                        vcl_actions(tokens, stage)
                    };
                    if let Err(error) = result {
                        let warning = format!("line {line}: {error}");
                        if !self.warnings.contains(&warning) {
                            self.warnings.push(warning);
                        }
                    }
                }
                VclStatement::If(branches, line) => {
                    for (condition, body) in branches {
                        if let Some(condition) = condition {
                            if let Err(error) = vcl_clauses(condition, stage, false) {
                                let warning = format!("line {line}: {error}");
                                if !self.warnings.contains(&warning) {
                                    self.warnings.push(warning);
                                }
                            }
                        }
                        self.skipped_statements(stage, body, hash_stage);
                    }
                }
            }
        }
    }

    fn statements(
        &mut self,
        stage: RuleStage,
        statements: &[VclStatement],
        guards: &[VclGuard],
        hash_stage: bool,
    ) {
        let mut pending: Vec<RuleAction> = Vec::new();
        let mut pending_line = 0;
        for statement in statements {
            match statement {
                VclStatement::Simple(tokens, line) => match if !hash_stage
                    && matches!(tokens.first(), Some(VclToken::Ident(name)) if name == "hash_data")
                {
                    Err("hash_data is only supported inside sub vcl_hash".to_owned())
                } else {
                    vcl_actions(tokens, stage)
                } {
                    Ok(actions) => {
                        if actions
                            .iter()
                            .any(|action| matches!(action, RuleAction::CookiePass))
                            && !guards
                                .iter()
                                .any(|guard| vcl_guard_requires_cookie(guard, &self.rules))
                        {
                            self.warnings.push(format!("line {line}: cookie_pass needs a branch guaranteed to require Cookie; use pass otherwise"));
                            continue;
                        }
                        if matches!(tokens.get(1), Some(VclToken::Ident(target)) if target == "req.url")
                            && actions
                                .iter()
                                .any(|action| matches!(action, RuleAction::StripQuery { .. }))
                        {
                            self.warnings.push(format!(
                                "line {line}: regsuball(req.url, ...) was converted to strip_query; query separators and empty values can differ; review the rule before saving"
                            ));
                            if tokens.iter().any(|token| {
                                matches!(token,
                                VclToken::Str(value) if value.contains("[a-z]+"))
                            }) {
                                self.warnings.push(format!(
                                    "line {line}: query parameter name class [a-z]+ was approximated as a wildcard"
                                ));
                            }
                            if tokens.iter().any(|token| {
                                matches!(token,
                                VclToken::Str(value) if value.ends_with(")=[^&]+"))
                            }) {
                                self.warnings.push(format!(
                                    "line {line}: the original regex preserves parameters with empty values, while strip_query also removes them"
                                ));
                            }
                        }

                        for action in actions {
                            if let Err(error) = validate_action(&action) {
                                self.warnings.push(format!("line {line}: {error}"));
                                continue;
                            }
                            if pending.len() >= MAX_RULE_ACTIONS {
                                self.push(
                                    stage,
                                    guards,
                                    std::mem::take(&mut pending),
                                    false,
                                    hash_stage,
                                    pending_line,
                                    Vec::new(),
                                );
                            }
                            if pending.is_empty() {
                                pending_line = *line;
                            }
                            pending.push(action);
                        }

                        let terminal = matches!(tokens.first(), Some(VclToken::Ident(word))
                            if word.eq_ignore_ascii_case("return"));
                        if terminal {
                            self.push(
                                stage,
                                guards,
                                std::mem::take(&mut pending),
                                true,
                                hash_stage,
                                *line,
                                Vec::new(),
                            );

                            if guards.is_empty() {
                                break;
                            }
                        }
                    }
                    Err(error) => {
                        self.warnings.push(format!("line {line}: {error}"));
                    }
                },
                VclStatement::If(branches, line) => {
                    if !pending.is_empty() {
                        self.push(
                            stage,
                            guards,
                            std::mem::take(&mut pending),
                            false,
                            hash_stage,
                            pending_line,
                            Vec::new(),
                        );
                    }
                    let mut predicates = Vec::new();
                    let mut valid = true;
                    for (condition, _) in branches {
                        match condition
                            .as_ref()
                            .map(|condition| vcl_clauses(condition, stage, false))
                            .unwrap_or_else(|| Ok(vec![Vec::new()]))
                        {
                            Ok(any) => predicates.push(VclBranch { any }),
                            Err(error) => {
                                self.warnings.push(format!("line {line}: {error}"));
                                valid = false;
                            }
                        }
                    }
                    let entry = valid
                        .then(|| {
                            self.push(
                                stage,
                                guards,
                                Vec::new(),
                                false,
                                hash_stage,
                                *line,
                                predicates,
                            )
                        })
                        .flatten();
                    let Some(entry) = entry else {
                        for (_, body) in branches {
                            self.skipped_statements(stage, body, hash_stage);
                        }
                        continue;
                    };
                    for (branch, (_, body)) in branches.iter().enumerate() {
                        let mut branch_guards = guards.to_vec();
                        branch_guards.push(VclGuard {
                            entry,
                            branch: branch as u16,
                        });
                        self.statements(stage, body, &branch_guards, hash_stage);
                    }
                }
            }
        }
        if !pending.is_empty() {
            self.push(
                stage,
                guards,
                pending,
                false,
                hash_stage,
                pending_line,
                Vec::new(),
            );
        }
    }
}

pub fn import_vcl(source: &str) -> Result<VclImport> {
    ensure!(
        source.len() <= MAX_VCL_BYTES,
        "VCL is limited to {} KiB",
        MAX_VCL_BYTES / 1024
    );
    let tokens = vcl_tokens(source)?;
    let mut parser = VclParser {
        tokens,
        position: 0,
        block_depth: 0,
        expression_depth: 0,
    };
    let mut builder = VclBuilder {
        rules: Vec::new(),
        warnings: Vec::new(),
        ids: HashSet::new(),
        group: format!("vcl-{:032x}", rand::random::<u128>()),
    };
    let mut found = false;
    while let Some(token) = parser.next() {
        match token {
            VclToken::Ident(word) if word == "sub" => {
                let line = parser.line();
                let name = match parser.next() {
                    Some(VclToken::Ident(name)) => name,
                    other => {
                        anyhow::bail!("line {line}: expected subroutine name, found {other:?}")
                    }
                };
                let body = parser.block()?;
                match vcl_stage(&name) {
                    Some(stage) => {
                        found = true;
                        builder.statements(stage, &body, &[], name == "vcl_hash");
                    }
                    None => builder
                        .warnings
                        .push(format!("line {line}: sub {name} is not imported")),
                }
            }
            VclToken::Ident(word) if matches!(word.as_str(), "vcl" | "import" | "include") => {
                while !matches!(parser.next(), Some(VclToken::Sym(";")) | None) {}
            }
            VclToken::Ident(word) if matches!(word.as_str(), "backend" | "acl" | "probe") => {
                let line = parser.line();
                parser.next();
                parser.block()?;
                builder.warnings.push(format!("line {line}: {word} definitions are not imported; configure backends and ACLs in RustProxy"));
            }
            other => anyhow::bail!("line {}: unexpected {other:?} at top level", parser.line()),
        }
    }
    ensure!(
        found,
        "no vcl_recv, vcl_backend_response or vcl_deliver subroutine found"
    );
    let count = builder.rules.len() as u16;
    for rule in &mut builder.rules {
        if let Some(flow) = &mut rule.vcl_flow {
            flow.count = count;
        }
    }
    validate_vcl_flows(&builder.rules)?;
    Ok(VclImport {
        rules: builder.rules,
        warnings: builder.warnings,
    })
}
