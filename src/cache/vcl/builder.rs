#[derive(Debug, Clone, Serialize)]
pub struct VclImport {
    pub rules: Vec<Rule>,
    pub warnings: Vec<String>,
}

struct VclBuilder {
    rules: Vec<Rule>,
    warnings: Vec<String>,
    ids: HashSet<String>,
    /// IDs of `@rule` lines anywhere in the source; generated IDs keep clear of them.
    reserved: HashSet<String>,
    group: String,
    /// Position of the first rule of `group`.
    base: usize,
    /// The `@block` that the current hook belongs to.
    block: Option<VclDirective>,
    /// The `@rule` line of the next rule in a block.
    next_rule: Option<VclDirective>,
}

fn new_vcl_group() -> String {
    format!("vcl-{:032x}", rand::random::<u128>())
}

impl VclBuilder {
    /// Ends the current VCL block; later statements start a new one.
    fn close_group(&mut self) {
        let count = (self.rules.len() - self.base) as u16;
        for flow in self.rules[self.base..]
            .iter_mut()
            .filter_map(|rule| rule.vcl_flow.as_mut())
        {
            flow.count = count;
        }
        self.base = self.rules.len();
        self.group = new_vcl_group();
        self.block = None;
    }

    fn open_block(&mut self, block: Option<VclDirective>) {
        let same = match (&self.block, &block) {
            (None, None) => true,
            (Some(open), Some(next)) => open.group.is_some() && open == next,
            _ => false,
        };
        if same {
            return;
        }
        self.close_group();
        if let Some(group) = block.as_ref().and_then(|block| block.group.clone()) {
            self.group = group;
        }
        self.block = block;
    }

    fn rule_id(&mut self, wanted: Option<String>, base: &str, line: usize) -> String {
        if let Some(id) = wanted {
            if self.ids.insert(id.clone()) {
                return id;
            }
            self.warnings.push(format!(
                "line {line}: rule id {id} is used twice; the later rule gets a new id"
            ));
        }
        let mut id = base.to_owned();
        let mut suffix = 2;
        while self.reserved.contains(&id) || !self.ids.insert(id.clone()) {
            id = format!("{base}-{suffix}");
            suffix += 1;
        }
        id
    }

    /// One graphical rule: `# @rule` and the `if` after it. It is read whole or not at all.
    fn flat_rule(
        &mut self,
        directive: &VclDirective,
        statement: Option<&VclStatement>,
        stage: RuleStage,
        hash_stage: bool,
        line: usize,
    ) {
        let parsed = (|| {
            let Some(VclStatement::If(branches, _)) = statement else {
                return Err("@rule needs an if (...) { ... } after it".to_owned());
            };
            let [(Some(condition), body)] = branches.as_slice() else {
                return Err(
                    "a @rule has no else; remove the @rule line to import a block".to_owned(),
                );
            };
            let (match_mode, conditions) = vcl_flat_conditions(condition, stage)?;
            let mut actions = Vec::new();
            let mut stop = false;
            for statement in body {
                let VclStatement::Simple(tokens, line) = statement else {
                    return Err(
                        "a @rule cannot contain another if; remove the @rule line to import a block"
                            .to_owned(),
                    );
                };
                if stop {
                    return Err(format!(
                        "line {line}: nothing runs after the end of the rule"
                    ));
                }
                actions.extend(
                    vcl_statement_actions(tokens, stage, hash_stage)
                        .map_err(|error| format!("line {line}: {error}"))?,
                );
                stop = vcl_terminal(tokens);
            }
            let fallback = if directive.match_any {
                RuleMatch::Any
            } else {
                RuleMatch::All
            };
            Ok((match_mode.unwrap_or(fallback), conditions, actions, stop))
        })();
        let (match_mode, conditions, actions, stop) = match parsed {
            Ok(parsed) => parsed,
            Err(error) => {
                self.warnings
                    .push(format!("line {line}: rule skipped: {error}"));
                return;
            }
        };
        if self.rules.len() >= MAX_CACHE_RULES {
            self.warnings.push(format!(
                "line {line}: rule limit reached, remaining VCL was skipped"
            ));
            return;
        }
        let base = format!("vcl-{}-{line}", stage.label());
        let rule = Rule {
            id: self.rule_id(directive.id.clone(), &base, line),
            name: directive.name.clone().unwrap_or_default(),
            enabled: directive.enabled.unwrap_or(true),
            stage,
            match_mode,
            conditions,
            actions,
            stop,
            hash_stage,
            vcl_flow: None,
            vhosts: directive.vhosts.clone().unwrap_or_default(),
        };
        match compile_rule(&rule, RuleOrigin::Global, "") {
            Ok(_) => self.rules.push(rule),
            Err(error) => self
                .warnings
                .push(format!("line {line}: rule skipped: {error}")),
        }
    }

    /// The body of one hook: blocks of plain VCL and graphical rules in their order.
    fn hook(&mut self, stage: RuleStage, body: &[VclStatement], hash_stage: bool) {
        if self.block.is_some() {
            self.statements(stage, body, &[], hash_stage);
            return;
        }
        let mut rest = body;
        while !rest.is_empty() {
            let plain = rest
                .iter()
                .position(|statement| matches!(statement, VclStatement::Directive(..)))
                .unwrap_or(rest.len());
            self.statements(stage, &rest[..plain], &[], hash_stage);
            rest = &rest[plain..];
            if let [VclStatement::Directive(directive, line), tail @ ..] = rest {
                self.close_group();
                self.flat_rule(directive, tail.first(), stage, hash_stage, *line);
                self.base = self.rules.len();
                rest = match tail.first() {
                    Some(VclStatement::Directive(..)) | None => tail,
                    Some(_) => &tail[1..],
                };
            }
        }
    }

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
        let condition_count: usize = self.rules[self.base..]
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
        let directive = self.next_rule.take();
        let id = self.rule_id(
            directive.as_ref().and_then(|rule| rule.id.clone()),
            &base,
            line,
        );
        let index = (self.rules.len() - self.base) as u16;
        let marker = !branches.is_empty();
        let rule = Rule {
            id,
            name: match directive {
                Some(directive) => directive.name.unwrap_or_default(),
                None => format!(
                    "VCL {}{} line {line}",
                    vcl_hook(stage, hash_stage),
                    if marker { " branch" } else { "" }
                ),
            },
            enabled: self
                .block
                .as_ref()
                .and_then(|block| block.enabled)
                .unwrap_or(true),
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
            vhosts: self
                .block
                .as_ref()
                .and_then(|block| block.vhosts.clone())
                .unwrap_or_default(),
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
                    let result = vcl_statement_actions(tokens, stage, hash_stage);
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
                VclStatement::Directive(..) => {}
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
                VclStatement::Simple(tokens, line) => {
                    match vcl_statement_actions(tokens, stage, hash_stage) {
                        Ok(actions) => {
                            if actions
                                .iter()
                                .any(|action| matches!(action, RuleAction::CookiePass))
                                && !guards.iter().any(|guard| {
                                    vcl_guard_requires_cookie(guard, &self.rules[self.base..])
                                })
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

                            if vcl_terminal(tokens) {
                                self.push(
                                    stage,
                                    guards,
                                    std::mem::take(&mut pending),
                                    true,
                                    hash_stage,
                                    *line,
                                    Vec::new(),
                                );

                                if guards.is_empty() && self.block.is_none() {
                                    break;
                                }
                            }
                        }
                        Err(error) => {
                            self.warnings.push(format!("line {line}: {error}"));
                        }
                    }
                }
                VclStatement::Directive(directive, line) => {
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
                    if self.block.is_none() {
                        self.warnings.push(format!(
                            "line {line}: @rule inside an if needs a @block line before the sub"
                        ));
                        continue;
                    }
                    if directive.match_any
                        || directive.enabled.is_some()
                        || directive.vhosts.is_some()
                    {
                        self.warnings.push(format!(
                            "line {line}: enabled and vhosts belong to the @block line; match has no meaning in a block"
                        ));
                    }
                    self.next_rule = Some(directive.clone());
                }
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
        self.next_rule = None;
    }
}

pub fn import_vcl(source: &str) -> Result<VclImport> {
    ensure!(
        source.len() <= MAX_VCL_BYTES,
        "VCL is limited to {} KiB",
        MAX_VCL_BYTES / 1024
    );
    let tokens = vcl_tokens(source)?;
    let reserved = tokens
        .iter()
        .filter_map(|(token, _)| match token {
            VclToken::Directive(directive) => directive.id.clone(),
            _ => None,
        })
        .collect();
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
        reserved,
        group: new_vcl_group(),
        base: 0,
        block: None,
        next_rule: None,
    };
    let mut found = false;
    let mut block = None;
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
                        builder.open_block(block.take());
                        builder.hook(stage, &body, name == "vcl_hash");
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
            VclToken::Directive(directive) if directive.block => {
                let line = parser.line();
                ensure!(
                    parser.is_ident("sub") && block.is_none(),
                    "line {line}: @block belongs directly before a sub"
                );
                block = Some(directive);
            }
            other => anyhow::bail!("line {}: unexpected {other:?} at top level", parser.line()),
        }
    }
    ensure!(
        found,
        "no vcl_recv, vcl_backend_response or vcl_deliver subroutine found"
    );
    builder.close_group();
    validate_vcl_flows(&builder.rules)?;
    Ok(VclImport {
        rules: builder.rules,
        warnings: builder.warnings,
    })
}
