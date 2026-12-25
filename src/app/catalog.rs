//! 检测到的本地/在线模型清单，以及按模型隔离的参数/用量辅助。

use super::*;

impl App {
    /// 汇总所有已检测到的本地/在线模型（包括激活与未激活），供 F3/F5/F6 使用。
    pub(crate) fn detected_models(&self) -> Vec<DetectedModel> {
        let active_key = self.active_model_key();
        let mut models: Vec<DetectedModel> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        fn push_model(models: &mut Vec<DetectedModel>, seen: &mut HashSet<String>, item: DetectedModel) {
            if seen.insert(item.key.clone()) {
                models.push(item);
            }
        }
        let strata_reachable = self.strata_status.reachable;
        let strata_status = if strata_reachable {
            "运行中".to_string()
        } else {
            self.strata_lifecycle.label().to_string()
        };
        for id in self.local_model_options() {
            let key = crate::app::multi_model::endpoint_key(&BackendKind::Strata, &id);
            let active = self.backend == BackendKind::Strata && key == active_key;
            let ctx = self.local_model_context(&id);
            push_model(
                &mut models,
                &mut seen,
                DetectedModel {
                    key,
                    backend: BackendKind::Strata,
                    provider_id: None,
                    model_id: id.clone(),
                    name: id.clone(),
                    local: true,
                    active,
                    available: strata_reachable,
                    status: strata_status.clone(),
                    detail: format!(
                        "本地 Strata · {} · 地址 {}",
                        self.strata_lifecycle.label(),
                        self.strata.effective_base_url
                    ),
                    context_length: ctx,
                    dsh_selection: None,
                },
            );
        }
        for p in self.providers.iter().filter(|p| p.config.kind == ProviderKind::Local) {
            let provider_id = p.id().to_string();
            let backend = BackendKind::Provider(provider_id.clone());
            let mut source: Vec<(String, Option<u64>)> =
                p.models.iter().map(|m| (m.id.clone(), m.context_length)).collect();
            if source.is_empty() {
                source = p.config.models.iter().map(|m| (m.clone(), None)).collect();
            }
            let mut seen_models = HashSet::new();
            for (model, ctx) in source {
                if !seen_models.insert(model.clone()) {
                    continue;
                }
                let key = crate::app::multi_model::endpoint_key(&backend, &model);
                let active = self.backend == backend && key == active_key;
                push_model(
                    &mut models,
                    &mut seen,
                    DetectedModel {
                        key,
                        backend: backend.clone(),
                        provider_id: Some(provider_id.clone()),
                        model_id: model.clone(),
                        name: model,
                        local: true,
                        active,
                        available: p.reachable,
                        status: p.status_line(),
                        detail: format!("本地提供方 {} · {}", p.name(), p.config.base_url),
                        context_length: ctx,
                        dsh_selection: None,
                    },
                );
            }
        }

        // 在线 DSH：模型目录（包含模型与思考档位）；即使未激活也列出所有检测到的模型。
        let dsh_connected = self.dsh_client.is_some() && matches!(self.dsh_status, DshConnStatus::Connected);
        let selected_dsh = self.dsh_selected_model.clone();
        if let Some(catalog) = &self.dsh_catalog {
            for group in &catalog.groups {
                let mut seen_models = HashSet::new();
                for m in &group.models {
                    if !seen_models.insert(m.id.clone()) {
                        continue;
                    }
                    let is_active = self.backend == BackendKind::Dsh
                        && selected_dsh.as_ref().is_some_and(|s| s.provider == group.id && s.model == m.id);
                    let effort = if is_active {
                        selected_dsh
                            .as_ref()
                            .and_then(|s| s.reasoning_effort.clone())
                            .or(m.default_effort.clone())
                    } else {
                        m.default_effort.clone()
                    };
                    let selection = DshModelSelection {
                        provider: group.id.clone(),
                        model: m.id.clone(),
                        reasoning_effort: effort.clone(),
                    };
                    let key = if is_active {
                        active_key.clone()
                    } else {
                        crate::app::multi_model::endpoint_key(
                            &BackendKind::Dsh,
                            &selection.to_config_string(),
                        )
                    };
                    push_model(
                        &mut models,
                        &mut seen,
                        DetectedModel {
                            key,
                            backend: BackendKind::Dsh,
                            provider_id: Some(group.id.clone()),
                            model_id: m.id.clone(),
                            name: format!("{} [{}]", m.name, m.id),
                            local: false,
                            active: is_active,
                            available: dsh_connected,
                            status: self.dsh_status.label().to_string(),
                            detail: format!(
                                "在线 DSH · {}（{}）{}",
                                group.name,
                                group.id,
                                effort.as_ref().map(|e| format!(" · 思考档位 {e}")).unwrap_or_default()
                            ),
                            context_length: None,
                            dsh_selection: Some(selection),
                        },
                    );
                }
            }
        }
        let dsh_seen = models.iter().any(|m| m.backend == BackendKind::Dsh);
        if !dsh_seen
            && (self.backend == BackendKind::Dsh
                || self.dsh_selected_model.is_some()
                || !self.config.dsh.model.trim().is_empty())
        {
            let selection = self
                .dsh_selected_model
                .clone()
                .or_else(|| DshModelSelection::parse_config(&self.config.dsh.model));
            let name = selection.as_ref().map(|s| s.display()).unwrap_or_else(|| "默认模型".to_string());
            let model_id =
                selection.as_ref().map(|s| s.model.clone()).unwrap_or_else(|| "default".to_string());
            let key = active_key.clone();
            push_model(
                &mut models,
                &mut seen,
                DetectedModel {
                    key,
                    backend: BackendKind::Dsh,
                    provider_id: selection.as_ref().map(|s| s.provider.clone()),
                    model_id,
                    name,
                    local: false,
                    active: self.backend == BackendKind::Dsh,
                    available: dsh_connected,
                    status: self.dsh_status.label().to_string(),
                    detail: format!(
                        "在线 DSH · {} · 模型目录{}",
                        self.backend_display_name(),
                        if self.dsh_catalog.is_some() { "已载入" } else { "未载入" }
                    ),
                    context_length: None,
                    dsh_selection: selection,
                },
            );
        }

        for p in self.providers.iter().filter(|p| p.config.kind == ProviderKind::Online) {
            let provider_id = p.id().to_string();
            let backend = BackendKind::Provider(provider_id.clone());
            let mut source: Vec<(String, Option<u64>)> =
                p.models.iter().map(|m| (m.id.clone(), m.context_length)).collect();
            if source.is_empty() {
                source = p.config.models.iter().map(|m| (m.clone(), None)).collect();
            }
            let mut seen_models = HashSet::new();
            for (model, ctx) in source {
                if !seen_models.insert(model.clone()) {
                    continue;
                }
                let key = crate::app::multi_model::endpoint_key(&backend, &model);
                let active = self.backend == backend && key == active_key;
                push_model(
                    &mut models,
                    &mut seen,
                    DetectedModel {
                        key,
                        backend: backend.clone(),
                        provider_id: Some(provider_id.clone()),
                        model_id: model.clone(),
                        name: model,
                        local: false,
                        active,
                        available: p.reachable,
                        status: p.status_line(),
                        detail: format!(
                            "在线提供方 {} · {} · key {}",
                            p.name(),
                            p.config.base_url,
                            p.config.masked_api_key()
                        ),
                        context_length: ctx,
                        dsh_selection: None,
                    },
                );
            }
        }

        // 确保当前激活模型始终出现在清单中（即使其提供方无模型目录或模型已失效）。
        if !models.iter().any(|m| m.active) {
            let (model_id, name, detail, provider_id, dsh_selection) = match &self.backend {
                BackendKind::Strata => (
                    self.effective_local_model(),
                    self.effective_local_model(),
                    format!("本地 Strata · {}", self.strata.effective_base_url),
                    None,
                    None,
                ),
                BackendKind::Dsh => {
                    let name = self.active_model_label();
                    let sel = self.dsh_selected_model.clone();
                    (
                        sel.as_ref().map(|s| s.model.clone()).unwrap_or_else(|| "default".into()),
                        name,
                        format!("在线 DSH · {}", self.active_title()),
                        sel.as_ref().map(|s| s.provider.clone()),
                        sel,
                    )
                }
                BackendKind::Provider(id) => {
                    let name = self.active_model_label();
                    let provider = self.find_provider(id);
                    let detail = provider
                        .map(|p| {
                            format!(
                                "{}提供方 {} · {}",
                                if p.config.kind == ProviderKind::Local { "本地" } else { "在线" },
                                p.name(),
                                p.config.base_url
                            )
                        })
                        .unwrap_or_else(|| format!("提供方 {id}"));
                    (name.clone(), name, detail, Some(id.clone()), None)
                }
            };
            push_model(
                &mut models,
                &mut seen,
                DetectedModel {
                    key: active_key,
                    backend: self.backend.clone(),
                    provider_id,
                    model_id,
                    name,
                    local: self.backend_is_local().unwrap_or(true),
                    active: true,
                    available: match &self.backend {
                        BackendKind::Strata => self.strata_status.reachable,
                        BackendKind::Dsh => dsh_connected,
                        BackendKind::Provider(id) => self.find_provider(id).is_some_and(|p| p.reachable),
                    },
                    status: match &self.backend {
                        BackendKind::Strata => strata_status,
                        BackendKind::Dsh => self.dsh_status.label().to_string(),
                        BackendKind::Provider(id) => self
                            .find_provider(id)
                            .map(|p| p.status_line().to_string())
                            .unwrap_or_else(|| "不可用".into()),
                    },
                    detail,
                    context_length: None,
                    dsh_selection,
                },
            );
        }
        models
    }

    pub(crate) fn model_params_for_key(&self, key: &str) -> ModelParams {
        self.config.model_params.get(key).cloned().unwrap_or_else(|| self.config.params.clone())
    }

    pub(crate) fn active_model_params(&self) -> ModelParams {
        self.model_params_for_key(&self.active_model_key())
    }

    pub(crate) fn model_params_for_key_mut(&mut self, key: &str) -> &mut ModelParams {
        if !self.config.model_params.contains_key(key) {
            let defaults = self.config.params.clone();
            self.config.model_params.insert(key.to_string(), defaults);
        }
        self.config.model_params.get_mut(key).expect("inserted model params")
    }

    pub(crate) fn remove_model_params_override(&mut self, key: &str) -> bool {
        self.config.model_params.remove(key).is_some()
    }

    /// 按模型键汇总 token 用量与参与会话数（本地/提供方来自本地缓存会话，DSH 优先远端会话统计）。
    pub(crate) fn model_usage_totals(&self) -> HashMap<String, (TokenTotals, usize)> {
        let mut out: HashMap<String, (TokenTotals, usize)> = HashMap::new();
        let add = |out: &mut HashMap<String, (TokenTotals, usize)>, key: String, totals: TokenTotals| {
            let entry = out.entry(key).or_default();
            entry.0.add_totals(&totals);
            entry.1 += 1;
        };
        let active_local_id = self.local_session.id.clone();
        let active_local_backend = self.local_session.backend.clone();
        let mut dsh_cached: Vec<Session> = Vec::new();
        for session in self.store.list_sessions() {
            let backend = BackendKind::parse(&session.backend).unwrap_or(BackendKind::Strata);
            if backend == BackendKind::Dsh {
                dsh_cached.push(session);
                continue;
            }
            if session.backend == active_local_backend && session.id == active_local_id {
                continue;
            }
            let key = crate::app::multi_model::endpoint_key(&backend, &session.model);
            add(&mut out, key, TokenTotals::from_messages(&session.messages));
        }
        if matches!(self.backend, BackendKind::Strata | BackendKind::Provider(_))
            && self.local_session.has_conversation()
        {
            let key = self.active_model_key();
            add(&mut out, key, TokenTotals::from_messages(&self.local_session.messages));
        }
        let mut remote_ids: HashSet<String> = HashSet::new();
        for s in &self.dsh_sessions {
            remote_ids.insert(s.id.clone());
            let model = s
                .model
                .as_ref()
                .map(|m| m.to_config_string())
                .unwrap_or_else(|| self.canonical_dsh_model_key());
            let key = crate::app::multi_model::endpoint_key(&BackendKind::Dsh, &model);
            if let Some(u) = &s.token_usage {
                let totals = TokenTotals {
                    prompt_tokens: u.input_total(),
                    completion_tokens: u.output,
                    total_tokens: u.total(),
                    cache_read_tokens: u.cache_read,
                    cache_write_tokens: u.cache_write,
                };
                add(&mut out, key, totals);
            } else {
                out.entry(key).or_insert((TokenTotals::default(), 0)).1 += 1;
            }
        }
        let mut cached_ids: HashSet<String> = HashSet::new();
        for session in &dsh_cached {
            cached_ids.insert(session.id.clone());
            if remote_ids.contains(&session.id) {
                continue;
            }
            let key = crate::app::multi_model::endpoint_key(&BackendKind::Dsh, &session.model);
            add(&mut out, key, TokenTotals::from_messages(&session.messages));
        }
        if self.backend == BackendKind::Dsh
            && !self.dsh_messages.is_empty()
            && self
                .dsh_active_session
                .as_ref()
                .is_none_or(|id| !remote_ids.contains(id) && !cached_ids.contains(id))
        {
            let key = self.active_model_key();
            add(&mut out, key, TokenTotals::from_messages(&self.dsh_messages));
        }
        out
    }

    /// 查找模型描述对应的用量（DSH 模型忽略思考档位差异）。
    ///
    /// DSH 会话模型键包含 `@思考档位`；同一模型的不同档位会拆成多个键。这里按
    /// `provider/model` 基础键确定性聚合所有档位，避免先命中 HashMap 中任意一个
    /// 档位键导致详情面板的 Token/会话数在多个值之间来回跳动。
    pub(crate) fn usage_for_detected_model(
        &self,
        model: &DetectedModel,
        totals: &HashMap<String, (TokenTotals, usize)>,
    ) -> (TokenTotals, usize) {
        if model.backend == BackendKind::Dsh {
            fn dsh_base(key: &str) -> Option<&str> {
                key.strip_prefix("dsh::").map(|rest| rest.split('@').next().unwrap_or(rest))
            }
            let model_base = dsh_base(&model.key);
            let selection_base =
                model.dsh_selection.as_ref().map(|sel| format!("{}/{}", sel.provider, sel.model));
            let mut summed = TokenTotals::default();
            let mut sessions = 0usize;
            let mut matched = false;
            for (key, (item_totals, item_sessions)) in totals {
                let Some(base) = dsh_base(key) else { continue };
                if Some(base) != model_base && selection_base.as_deref() != Some(base) {
                    continue;
                }
                summed.add_totals(item_totals);
                sessions += *item_sessions;
                matched = true;
            }
            if matched {
                return (summed, sessions);
            }
        } else if let Some(v) = totals.get(&model.key) {
            return v.clone();
        }
        (TokenTotals::default(), 0)
    }

    /// F3 用量/余额面板中显示的余额摘要（本地无在线余额；在线提供方/DSH 显示实时余额）。
    pub(crate) fn model_balance_label(&self, model: &DetectedModel) -> String {
        match &model.backend {
            BackendKind::Strata => "本地 · 无在线余额".to_string(),
            BackendKind::Provider(id) => {
                let Some(provider) = self.find_provider(id) else {
                    return "提供方不可用".to_string();
                };
                if provider.config.kind == ProviderKind::Local {
                    "本地 · 无在线余额".to_string()
                } else {
                    let status = self.provider_balances.get(id).cloned().unwrap_or(BalanceStatus::Idle);
                    match status {
                        BalanceStatus::Idle => "未查询（R 刷新）".to_string(),
                        BalanceStatus::Loading => "查询中…".to_string(),
                        BalanceStatus::Ready(list) => {
                            if list.is_empty() {
                                "余额 --".to_string()
                            } else {
                                let parts: Vec<String> = list
                                    .iter()
                                    .map(|b| format!("{} {}", format_amount(&b.total), b.currency))
                                    .collect();
                                format!("余额 {}", parts.join(" / "))
                            }
                        }
                        BalanceStatus::Unsupported(_) => "余额接口不支持".to_string(),
                        BalanceStatus::Error(_) => "余额查询失败".to_string(),
                    }
                }
            }
            BackendKind::Dsh => {
                if self.dsh_client.is_none() || !matches!(self.dsh_status, DshConnStatus::Connected) {
                    return "未连接 DSH".to_string();
                }
                let (text, _) = dsh_balance_summary(&self.dsh_account_info, self.dsh_account_loading);
                text
            }
        }
    }

    /// 刷新 F3 用量与余额快照：打开/按 R 时冻结当前数值，面板打开期间数字不再跳动。
    pub(crate) fn refresh_usage_snapshot(&mut self) {
        self.usage_totals_snapshot = self.model_usage_totals();
        self.usage_balance_snapshot =
            self.usage_models.iter().map(|m| (m.key.clone(), self.model_balance_label(m))).collect();
    }

    /// 仅更新 F3 余额快照（异步余额查询完成时，从“查询中”更新为最终余额；不影响用量数字稳定）。
    pub(crate) fn refresh_usage_balance_snapshot(&mut self) {
        self.usage_balance_snapshot =
            self.usage_models.iter().map(|m| (m.key.clone(), self.model_balance_label(m))).collect();
    }
}
