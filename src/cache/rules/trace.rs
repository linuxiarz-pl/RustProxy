/// Why a rule did or did not act on a test request. Rules after the end of a stage are absent.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RuleTrace {
    pub id: String,
    pub origin: RuleOrigin,
    pub matched: bool,
    /// The enclosing VCL branches were taken; always true for graphical rules.
    pub reached: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<bool>,
    /// For the `if` of a VCL block: branches, their alternatives and the conditions of each.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<Vec<Vec<bool>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<u16>,
}

impl CompiledRule {
    fn trace(
        &self,
        request: &RuleView,
        response: Option<(StatusCode, &HeaderMap)>,
        choices: &VclChoices,
    ) -> RuleTrace {
        let test = |conditions: &[CompiledCondition]| -> Vec<bool> {
            conditions
                .iter()
                .map(|condition| condition.matches(request, response))
                .collect()
        };
        let mut choices = choices.clone();
        let matched = self.matches_with_flow(request, response, &mut choices);
        let mut trace = RuleTrace {
            id: self.id.clone(),
            origin: self.origin,
            matched,
            reached: true,
            conditions: test(&self.conditions),
            branches: Vec::new(),
            branch: None,
        };
        if let Some(flow) = &self.vcl_flow {
            trace.reached = flow
                .guards
                .iter()
                .zip(&flow.guard_slots)
                .all(|(guard, slot)| choices[*slot] == guard.branch);
            trace.branches = flow
                .branches
                .iter()
                .map(|branch| branch.iter().map(|clause| test(clause)).collect())
                .collect();
            if trace.reached && !flow.branches.is_empty() {
                trace.branch = Some(choices[flow.slot]).filter(|branch| *branch != NO_BRANCH);
            }
        }
        trace
    }
}

impl CompiledRules {
    pub fn trace_request(&self, request: &RuleRequest) -> Vec<RuleTrace> {
        let mut traces = Vec::new();
        self.decide_with(request.view(), false, |rule, view, choices| {
            traces.push(rule.trace(view, None, choices));
        });
        traces
    }
    pub fn trace_response(
        &self,
        request: &RuleRequest,
        status: StatusCode,
        headers: &HeaderMap,
    ) -> Vec<RuleTrace> {
        let (view, mut traces) = (request.view(), Vec::new());
        self.run_response(
            &view,
            status,
            headers,
            false,
            |rule, headers, choices| {
                traces.push(rule.trace(&view, Some((status, headers)), choices));
            },
            |_| {},
            |_, _, _| {},
        );
        traces
    }
    pub fn trace_deliver(
        &self,
        request: &RuleRequest,
        status: StatusCode,
        headers: &HeaderMap,
    ) -> Vec<RuleTrace> {
        let (view, mut traces, mut headers) = (request.view(), Vec::new(), headers.clone());
        self.run_deliver(
            &view,
            status,
            &mut headers,
            false,
            |rule, headers, choices| {
                traces.push(rule.trace(&view, Some((status, headers)), choices));
            },
            |_| {},
            |_| {},
        );
        traces
    }
}
