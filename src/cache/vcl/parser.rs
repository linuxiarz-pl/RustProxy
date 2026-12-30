#[derive(Debug, Clone)]
enum VclStatement {
    If(Vec<(Option<VclExpr>, Vec<VclStatement>)>, usize),
    Simple(Vec<VclToken>, usize),
    Directive(VclDirective, usize),
}

#[derive(Debug, Clone)]
enum VclExpr {
    And(Vec<VclExpr>),
    Or(Vec<VclExpr>),
    Not(Box<VclExpr>),
    Atom(Vec<VclToken>),
}

struct VclParser {
    tokens: Vec<(VclToken, usize)>,
    position: usize,
    block_depth: usize,
    expression_depth: usize,
}

impl VclParser {
    fn peek(&self) -> Option<&VclToken> {
        self.tokens.get(self.position).map(|(token, _)| token)
    }
    fn line(&self) -> usize {
        self.tokens
            .get(self.position)
            .or(self.tokens.last())
            .map(|(_, line)| *line)
            .unwrap_or(0)
    }
    fn next(&mut self) -> Option<VclToken> {
        let token = self
            .tokens
            .get(self.position)
            .map(|(token, _)| token.clone());
        self.position += 1;
        token
    }
    fn is_sym(&self, symbol: &str) -> bool {
        matches!(self.peek(), Some(VclToken::Sym(value)) if *value == symbol)
    }
    fn is_ident(&self, name: &str) -> bool {
        matches!(self.peek(), Some(VclToken::Ident(value)) if value == name)
    }
    fn expect(&mut self, symbol: &str) -> Result<()> {
        let line = self.line();
        match self.next() {
            Some(VclToken::Sym(value)) if value == symbol => Ok(()),
            other => anyhow::bail!("line {line}: expected {symbol:?}, found {other:?}"),
        }
    }
    fn block(&mut self) -> Result<Vec<VclStatement>> {
        ensure!(
            self.block_depth < MAX_VCL_PARSE_DEPTH,
            "line {}: VCL block nesting exceeds {MAX_VCL_PARSE_DEPTH}",
            self.line()
        );
        self.block_depth += 1;
        let result = self.block_inner();
        self.block_depth -= 1;
        result
    }
    fn block_inner(&mut self) -> Result<Vec<VclStatement>> {
        self.expect("{")?;
        let mut statements = Vec::new();
        while !self.is_sym("}") {
            ensure!(
                self.peek().is_some(),
                "unexpected end of VCL inside a block"
            );
            statements.push(self.statement()?);
        }
        self.expect("}")?;
        Ok(statements)
    }
    fn statement(&mut self) -> Result<VclStatement> {
        let line = self.line();
        if let Some(VclToken::Directive(directive)) = self.peek() {
            let directive = directive.clone();
            self.next();
            ensure!(
                !directive.block,
                "line {line}: @block belongs before a sub, not inside it"
            );
            return Ok(VclStatement::Directive(directive, line));
        }
        if self.is_ident("if") {
            self.next();
            let mut branches = vec![(Some(self.condition()?), self.block()?)];
            loop {
                if self.is_ident("elsif") || self.is_ident("elseif") {
                    self.next();
                    branches.push((Some(self.condition()?), self.block()?));
                } else if self.is_ident("else") {
                    self.next();
                    if self.is_ident("if") {
                        self.next();
                        branches.push((Some(self.condition()?), self.block()?));
                    } else {
                        branches.push((None, self.block()?));
                        break;
                    }
                } else {
                    break;
                }
            }
            return Ok(VclStatement::If(branches, line));
        }
        let mut tokens = Vec::new();
        let mut depth = 0usize;
        loop {
            match self.next() {
                None => anyhow::bail!("line {line}: missing ';'"),
                Some(VclToken::Sym(";")) if depth == 0 => break,
                Some(token) => {
                    if token == VclToken::Sym("(") {
                        depth += 1;
                    } else if token == VclToken::Sym(")") {
                        depth = depth.saturating_sub(1);
                    }
                    tokens.push(token);
                }
            }
        }
        Ok(VclStatement::Simple(tokens, line))
    }
    fn condition(&mut self) -> Result<VclExpr> {
        self.expect("(")?;
        let expr = self.or_expr()?;
        self.expect(")")?;
        Ok(expr)
    }
    fn or_expr(&mut self) -> Result<VclExpr> {
        let mut items = vec![self.and_expr()?];
        while self.is_sym("||") {
            self.next();
            items.push(self.and_expr()?);
        }
        Ok(if items.len() == 1 {
            items.remove(0)
        } else {
            VclExpr::Or(items)
        })
    }
    fn and_expr(&mut self) -> Result<VclExpr> {
        let mut items = vec![self.unary()?];
        while self.is_sym("&&") {
            self.next();
            items.push(self.unary()?);
        }
        Ok(if items.len() == 1 {
            items.remove(0)
        } else {
            VclExpr::And(items)
        })
    }
    fn unary(&mut self) -> Result<VclExpr> {
        ensure!(
            self.expression_depth < MAX_VCL_PARSE_DEPTH,
            "line {}: VCL expression nesting exceeds {MAX_VCL_PARSE_DEPTH}",
            self.line()
        );
        self.expression_depth += 1;
        let result = self.unary_inner();
        self.expression_depth -= 1;
        result
    }
    fn unary_inner(&mut self) -> Result<VclExpr> {
        if self.is_sym("!") {
            self.next();
            return Ok(VclExpr::Not(Box::new(self.unary()?)));
        }
        if self.is_sym("(") {
            self.next();
            let expr = self.or_expr()?;
            self.expect(")")?;
            return Ok(expr);
        }
        let mut atom = Vec::new();
        let call =
            matches!(self.peek(), Some(VclToken::Ident(name)) if name.starts_with("rustproxy."));
        while let Some(token) = self.peek() {
            if call && token == &VclToken::Sym(")") && atom.get(1) == Some(&VclToken::Sym("(")) {
                self.next();
                atom.push(VclToken::Sym(")"));
                break;
            }
            if matches!(
                token,
                VclToken::Sym("&&") | VclToken::Sym("||") | VclToken::Sym(")")
            ) {
                break;
            }
            atom.push(self.next().unwrap_or(VclToken::Sym(";")));
        }
        ensure!(!atom.is_empty(), "line {}: empty condition", self.line());
        Ok(VclExpr::Atom(atom))
    }
}
