//! XML syntax which generates the same shared data/configuration as handwritten code.
use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as Tokens};
use quote::{ToTokens, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{Expr, Ident, LitStr, Token, parenthesized};

struct Input {
    api: Tokens,
    nodes: Vec<Node>,
}
#[derive(Clone)]
enum Value {
    Literal(LitStr),
    Expr(Expr),
    Flag,
}
#[derive(Clone)]
struct Attribute {
    name: String,
    span: Span,
    value: Value,
}
#[derive(Clone)]
enum Node {
    Text(LitStr),
    Expr(Expr),
    Element {
        path: syn::Path,
        factory: Option<Expr>,
        attrs: Vec<Attribute>,
        children: Vec<Node>,
        widget: bool,
        self_closed: bool,
    },
    Fragment(Vec<Node>),
}
fn path(input: ParseStream<'_>) -> syn::Result<syn::Path> {
    let first: Ident = input.call(Ident::parse_any)?;
    let mut segments = syn::punctuated::Punctuated::new();
    segments.push(first.into());
    while input.peek(Token![::]) {
        let separator = input.parse()?;
        segments.push_punct(separator);
        let next: Ident = input.call(Ident::parse_any)?;
        segments.push_value(next.into());
    }
    Ok(syn::Path {
        leading_colon: None,
        segments,
    })
}
fn nodes(input: ParseStream<'_>, depth: usize) -> syn::Result<Vec<Node>> {
    if depth > 64 {
        return Err(input.error("XML template exceeds depth 64"));
    }
    let mut values = Vec::new();
    while !input.is_empty() && !(input.peek(Token![<]) && input.peek2(Token![/])) {
        values.push(node(input, depth)?);
    }
    Ok(values)
}
fn expression(input: ParseStream<'_>) -> syn::Result<Expr> {
    let block: syn::Block = input.parse()?;
    if block.stmts.len() == 1
        && let syn::Stmt::Expr(value, None) = &block.stmts[0]
    {
        return Ok(value.clone());
    }
    Ok(Expr::Block(syn::ExprBlock {
        attrs: Vec::new(),
        label: None,
        block,
    }))
}
fn node(input: ParseStream<'_>, depth: usize) -> syn::Result<Node> {
    if input.peek(LitStr) {
        return Ok(Node::Text(input.parse()?));
    }
    if input.peek(syn::token::Brace) {
        return Ok(Node::Expr(expression(input)?));
    }
    if !input.peek(Token![<]) {
        return Err(input.error("expected <tag>, quoted text, or {Rust expression}"));
    }
    input.parse::<Token![<]>()?;
    if input.peek(Token![>]) {
        input.parse::<Token![>]>()?;
        let children = nodes(input, depth + 1)?;
        input.parse::<Token![<]>()?;
        input.parse::<Token![/]>()?;
        input.parse::<Token![>]>()?;
        return Ok(Node::Fragment(children));
    }
    let factory = if input.peek(syn::token::Brace) {
        Some(expression(input)?)
    } else {
        None
    };
    let tag = if let Some(factory) = &factory {
        syn::parse_quote_spanned!(factory.span()=>__glory_factory)
    } else {
        path(input)?
    };
    let widget = factory.is_some()
        || tag.segments.len() > 1
        || tag
            .segments
            .last()
            .unwrap()
            .ident
            .to_string()
            .starts_with(char::is_uppercase);
    let mut attrs = Vec::new();
    while !input.peek(Token![>]) && !input.peek(Token![/]) {
        let ident: Ident = input.call(Ident::parse_any)?;
        let span = ident.span();
        let mut name = ident.to_string();
        while input.peek(Token![-]) || input.peek(Token![:]) {
            let separator: proc_macro2::Punct = input.parse()?;
            let part: Ident = input.call(Ident::parse_any)?;
            name.push(separator.as_char());
            name.push_str(&part.to_string());
        }
        let value = if input.peek(Token![=]) {
            input.parse::<Token![=]>()?;
            if input.peek(LitStr) {
                Value::Literal(input.parse()?)
            } else if input.peek(syn::token::Brace) {
                Value::Expr(expression(input)?)
            } else {
                return Err(input.error("attribute values must be quoted or enclosed in braces"));
            }
        } else {
            Value::Flag
        };
        if attrs.iter().any(|a: &Attribute| a.name == name) {
            return Err(syn::Error::new(span, "duplicate XML attribute"));
        }
        attrs.push(Attribute { name, span, value });
    }
    let self_closed = input.peek(Token![/]);
    let children = if self_closed {
        input.parse::<Token![/]>()?;
        input.parse::<Token![>]>()?;
        Vec::new()
    } else {
        input.parse::<Token![>]>()?;
        let children = nodes(input, depth + 1)?;
        input.parse::<Token![<]>()?;
        input.parse::<Token![/]>()?;
        if factory.is_none() {
            let closing = path(input)?;
            if closing.to_token_stream().to_string() != tag.to_token_stream().to_string() {
                return Err(syn::Error::new(
                    closing.span(),
                    "closing tag does not match opening tag",
                ));
            }
        }
        input.parse::<Token![>]>()?;
        children
    };
    Ok(Node::Element {
        path: tag,
        factory,
        attrs,
        children,
        widget,
        self_closed,
    })
}
impl Parse for Input {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let content;
        parenthesized!(content in input);
        let api = content.parse()?;
        input.parse::<Token![;]>()?;
        let nodes = nodes(input, 0)?;
        if !input.is_empty() {
            return Err(input.error("unexpected closing tag"));
        }
        if nodes.is_empty() {
            return Err(input.error("empty XML view"));
        }
        Ok(Self { api, nodes })
    }
}
struct Emitter {
    api: Tokens,
    live: bool,
    actions: Vec<Tokens>,
    slots: usize,
    count: usize,
    bytes: usize,
}
impl Emitter {
    fn widget_sequence(&self, nodes: &[Node]) -> syn::Result<Option<Tokens>> {
        if nodes.is_empty() {
            return Ok(None);
        }
        let mut values = Vec::new();
        for node in nodes {
            match node {
                Node::Element {
                    path,
                    factory,
                    attrs,
                    children,
                    widget: true,
                    ..
                } if !matches!(
                    path.to_token_stream().to_string().as_str(),
                    "Each" | "Show" | "Content"
                ) =>
                {
                    values.push(self.widget(path, factory.as_ref(), attrs, children)?);
                }
                Node::Fragment(children) => {
                    let Some(value) = self.widget_sequence(children)? else {
                        return Ok(None);
                    };
                    values.push(value);
                }
                _ => return Ok(None),
            }
        }
        if values.len() == 1 {
            return Ok(values.pop());
        }
        let api = &self.api;
        Ok(Some(
            quote!(#api::fragment(::std::vec![#(::std::boxed::Box::new(#values) as ::std::boxed::Box<dyn #api::Widget>),*])),
        ))
    }
    fn slot(&mut self, kind: &str) -> syn::Result<Tokens> {
        if self.slots >= 256 {
            return Err(syn::Error::new(
                Span::call_site(),
                "XML template exceeds 256 dynamic targets",
            ));
        }
        let name = LitStr::new(&format!("__glory_slot_{}", self.slots), Span::call_site());
        self.slots += 1;
        let ty = Ident::new(kind, Span::call_site());
        let api = &self.api;
        Ok(quote!(#api::#ty::new(#name)))
    }
    fn value(value: &Value) -> syn::Result<Tokens> {
        match value {
            Value::Literal(v) => Ok(quote!(#v)),
            Value::Expr(e) => Ok(quote!(#e)),
            Value::Flag => Err(syn::Error::new(Span::call_site(), "expected a value")),
        }
    }
    fn closure(expr: &Expr) -> bool {
        match expr {
            Expr::Closure(_) => true,
            Expr::Paren(value) => Self::closure(&value.expr),
            Expr::Group(value) => Self::closure(&value.expr),
            Expr::Block(value) => value
                .block
                .stmts
                .last()
                .is_some_and(|s| matches!(s,syn::Stmt::Expr(expr,None) if Self::closure(expr))),
            _ => false,
        }
    }
    fn bind(&mut self, slot: &Tokens, expr: &Expr) {
        let is_closure = Self::closure(expr);
        if is_closure {
            self.actions
                .push(quote_spanned!(expr.span()=> .watch(#slot,#expr)));
        } else {
            self.actions
                .push(quote_spanned!(expr.span()=> .bind(#slot,#expr)));
        }
    }
    fn widget(
        &self,
        path: &syn::Path,
        factory: Option<&Expr>,
        attrs: &[Attribute],
        children: &[Node],
    ) -> syn::Result<Tokens> {
        let api = &self.api;
        let mut setters = Vec::new();
        let mut initial = factory
            .map(|expr| quote!(#expr))
            .unwrap_or_else(|| quote!(<#path as ::core::default::Default>::default()));
        for attr in attrs {
            if attr.name == "init" {
                if factory.is_some() {
                    return Err(syn::Error::new(
                        attr.span,
                        "factory tags already specify their initializer",
                    ));
                }
                let value = Self::value(&attr.value)?;
                initial = quote!({let __glory_initial:#path=#value;__glory_initial});
                continue;
            }
            if let Some(event) = attr.name.strip_prefix("on:") {
                if matches!(attr.value, Value::Flag | Value::Literal(_)) {
                    return Err(syn::Error::new(
                        attr.span,
                        "widget event requires {handler}",
                    ));
                }
                let mut ident = syn::parse_str::<Ident>(event).map_err(|_| {
                    syn::Error::new(
                        attr.span,
                        "widget event must be a valid event descriptor name",
                    )
                })?;
                ident.set_span(attr.span);
                let value = Self::value(&attr.value)?;
                setters.push(quote_spanned!(attr.span=>.on(#api::events::#ident, #value)));
                continue;
            }
            let method = if attr.name == "children" {
                "fill"
            } else {
                &attr.name
            };
            let ident = syn::parse_str::<Ident>(method).map_err(|_| {
                syn::Error::new(
                    attr.span,
                    "widget properties must be Rust builder method names",
                )
            })?;
            if matches!(attr.value, Value::Flag) {
                setters.push(quote_spanned!(attr.span=>.#ident()));
                continue;
            }
            let value = Self::value(&attr.value)?;
            setters.push(quote_spanned!(attr.span=>.#ident(#value)));
        }
        if !children.is_empty() {
            if attrs
                .iter()
                .any(|a| matches!(a.name.as_str(), "children" | "fill"))
            {
                return Err(syn::Error::new(path.span(), "children supplied twice"));
            }
            let nested = if let Some(widgets) = self.widget_sequence(children)? {
                widgets
            } else {
                expand(
                    Input {
                        api: api.clone(),
                        nodes: children.to_vec(),
                    },
                    true,
                )?
            };
            setters.push(quote!(.fill(#api::defer(move || #nested))));
        }
        let configured = quote!((#initial) #(#setters)*);
        Ok(if factory.is_some() {
            quote!(#api::defer(move || #configured))
        } else {
            configured
        })
    }
    fn emit_nodes(
        &mut self,
        nodes: &[Node],
        parent: Option<&str>,
        in_button: bool,
    ) -> syn::Result<Vec<Tokens>> {
        let mut output = Vec::new();
        for node in nodes {
            if let Node::Fragment(children) = node {
                output.extend(self.emit_nodes(children, parent, in_button)?);
                continue;
            }
            output.push(self.emit(node, parent, in_button)?);
        }
        Ok(output)
    }
    fn emit(&mut self, node: &Node, parent: Option<&str>, in_button: bool) -> syn::Result<Tokens> {
        self.count += 1;
        if self.count > 256 {
            return Err(syn::Error::new(
                Span::call_site(),
                "XML template exceeds 256 static nodes",
            ));
        }
        let api = self.api.clone();
        match node {
            Node::Text(value) => {
                if parent.is_some_and(|p| matches!(p, "table" | "tbody" | "tr"))
                    && !value.value().trim().is_empty()
                {
                    return Err(syn::Error::new(
                        value.span(),
                        "table structure cannot contain direct text",
                    ));
                }
                self.bytes += value.value().len();
                Ok(quote_spanned!(value.span()=> #api::text(#value)))
            }
            Node::Expr(expr) => {
                if parent.is_some_and(|p| matches!(p, "table" | "tbody" | "tr")) {
                    return Err(syn::Error::new(
                        expr.span(),
                        "table structure requires Each/Content or its valid child tags",
                    ));
                }
                if !self.live {
                    return Err(syn::Error::new(
                        expr.span(),
                        "template! declares data; use <field slot={FIELD}/> or view! for values",
                    ));
                }
                let slot = self.slot("Field")?;
                self.bind(&slot, expr);
                Ok(quote_spanned!(expr.span()=>#api::field(#slot)))
            }
            Node::Fragment(_) => unreachable!(),
            Node::Element {
                path,
                factory,
                attrs,
                children,
                widget,
                self_closed,
            } => {
                if *widget {
                    if !self.live {
                        return Err(syn::Error::new(path.span(), "widgets require view!"));
                    }
                    if parent.is_some_and(|p| !matches!(p, "div" | "tbody" | "td")) {
                        return Err(syn::Error::new(
                            path.span(),
                            "nested widgets require a div parent in this profile",
                        ));
                    }
                    let tag = path.to_token_stream().to_string();
                    if matches!(tag.as_str(), "Each" | "Show" | "Content") {
                        let get = |name: &str| -> syn::Result<Tokens> {
                            attrs
                                .iter()
                                .find(|a| a.name == name)
                                .map(|a| Self::value(&a.value))
                                .unwrap_or_else(|| {
                                    Err(syn::Error::new(
                                        path.span(),
                                        format!("{tag} requires {name}"),
                                    ))
                                })
                        };
                        let allowed: &[&str] = match tag.as_str() {
                            "Each" => &["each", "key", "children", "seed"],
                            "Show" => &["when", "children", "fallback"],
                            _ => &["value"],
                        };
                        if let Some(a) = attrs.iter().find(|a| !allowed.contains(&a.name.as_str()))
                        {
                            return Err(syn::Error::new(a.span, "unknown structural property"));
                        }
                        let value = match tag.as_str() {
                            "Each" => {
                                if !self_closed {
                                    return Err(syn::Error::new(
                                        path.span(),
                                        "Each uses children={move |row| view! {...}}",
                                    ));
                                }
                                let source = get("each")?;
                                let key = attrs
                                    .iter()
                                    .find(|a| a.name == "key")
                                    .map(|a| Self::value(&a.value))
                                    .transpose()?;
                                let keyed = key.map(|key| quote!(.key(#key)));
                                let seed = attrs.iter().any(|a| a.name == "seed");
                                if seed && attrs.iter().any(|a| a.name == "children") {
                                    return Err(syn::Error::new(
                                        path.span(),
                                        "Each accepts either children or seed",
                                    ));
                                }
                                let factory = get(if seed { "seed" } else { "children" })?;
                                if seed {
                                    quote!(#api::each(#source)#keyed.seed(#factory))
                                } else {
                                    quote!(#api::each(#source)#keyed.children(#factory))
                                }
                            }
                            "Show" => {
                                let when = get("when")?;
                                let yes = if children.is_empty() {
                                    get("children")?
                                } else {
                                    if attrs.iter().any(|a| a.name == "children") {
                                        return Err(syn::Error::new(
                                            path.span(),
                                            "children supplied twice",
                                        ));
                                    }
                                    let nested = expand(
                                        Input {
                                            api: api.clone(),
                                            nodes: children.clone(),
                                        },
                                        true,
                                    )?;
                                    quote!(move || #nested)
                                };
                                let no = attrs
                                    .iter()
                                    .find(|a| a.name == "fallback")
                                    .map(|a| Self::value(&a.value))
                                    .transpose()?
                                    .unwrap_or_else(|| quote!(||#api::empty()));
                                quote!(#api::show(#when,#yes,#no))
                            }
                            _ => {
                                if !self_closed {
                                    return Err(syn::Error::new(
                                        path.span(),
                                        "Content uses value={view}",
                                    ));
                                }
                                let value = get("value")?;
                                quote!(#api::lazy({let __glory_content=#value;move || #api::fragment(__glory_content)}))
                            }
                        };
                        let outlet = self.slot("Outlet")?;
                        self.actions.push(quote!(.child(#outlet,#value)));
                        return Ok(quote!(#api::outlet(#outlet)));
                    }
                    let props = self.widget(path, factory.as_ref(), attrs, children)?;
                    let outlet = self.slot("Outlet")?;
                    self.actions
                        .push(quote!(.child(#outlet,#api::lazy({let __glory_widget=#props;move || __glory_widget}))));
                    return Ok(quote!(#api::outlet(#outlet)));
                }
                let tag = path.segments.last().unwrap().ident.to_string();
                if !self.live && matches!(tag.as_str(), "field" | "outlet") {
                    if !self_closed || attrs.len() != 1 || attrs[0].name != "slot" {
                        return Err(syn::Error::new(
                            path.span(),
                            "slot declaration must be <field slot={FIELD}/> or <outlet slot={OUTLET}/>",
                        ));
                    }
                    if tag == "outlet"
                        && parent.is_some_and(|p| !matches!(p, "div" | "tbody" | "td"))
                    {
                        return Err(syn::Error::new(path.span(), "outlets require a div parent"));
                    }
                    let value = Self::value(&attrs[0].value)?;
                    let function = Ident::new(&tag, path.span());
                    return Ok(quote!(#api::#function(#value)));
                }
                if !matches!(
                    tag.as_str(),
                    "div" | "span" | "button" | "a" | "h1" | "table" | "tbody" | "tr" | "td"
                ) {
                    return Err(syn::Error::new(
                        path.span(),
                        "unsupported HTML tag in the display template",
                    ));
                }
                if match parent {
                    Some("table") => tag != "tbody",
                    Some("tbody") => tag != "tr",
                    Some("tr") => tag != "td",
                    Some("span" | "button" | "a" | "h1") => tag != "span",
                    _ => parent.is_some() && matches!(tag.as_str(), "tbody" | "tr" | "td"),
                } || in_button && matches!(tag.as_str(), "button" | "a")
                {
                    return Err(syn::Error::new(path.span(), "invalid HTML content context"));
                }
                let mut attributes = Vec::new();
                let mut emitted_names = Vec::new();
                for attr in attrs {
                    let name = &attr.name;
                    let value = match &attr.value {
                        Value::Flag => quote!(""),
                        _ => Self::value(&attr.value)?,
                    };
                    if name == "on:click" {
                        if matches!(attr.value, Value::Flag | Value::Literal(_)) {
                            return Err(syn::Error::new(
                                attr.span,
                                "click requires {callback} or a Click declaration in template!",
                            ));
                        }
                        let slot = if self.live {
                            let slot = self.slot("Click")?;
                            self.actions
                                .push(quote_spanned!(attr.span=>.on_click(#slot,#value)));
                            slot
                        } else {
                            value
                        };
                        attributes.push(quote!(#api::on_click(#slot)));
                        continue;
                    }
                    if name == "children" {
                        if !matches!(tag.as_str(), "div" | "tbody" | "td") || !children.is_empty() {
                            return Err(syn::Error::new(
                                attr.span,
                                "children outlet requires an empty div",
                            ));
                        }
                        attributes.push(quote!(#api::children(#value)));
                        continue;
                    }
                    if let Some(token) = name.strip_prefix("class:") {
                        if token.is_empty()
                            || token.len() > 128
                            || !token
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                        {
                            return Err(syn::Error::new(attr.span, "invalid class toggle token"));
                        }
                        if attrs
                            .iter()
                            .any(|a| a.name == "class" && matches!(a.value, Value::Expr(_)))
                        {
                            return Err(syn::Error::new(
                                attr.span,
                                "class toggles cannot share a dynamic whole class attribute",
                            ));
                        }
                        let Value::Expr(expr) = &attr.value else {
                            return Err(syn::Error::new(
                                attr.span,
                                "class toggle requires {bool source} or a Field in template!",
                            ));
                        };
                        let token = LitStr::new(token, attr.span);
                        let slot = if self.live {
                            let slot = self.slot("Field")?;
                            let value = if Self::closure(expr) {
                                quote!(#api::computed(#expr))
                            } else {
                                quote!(#expr)
                            };
                            self.actions.push(quote!(.class_when(#slot,#value)));
                            slot
                        } else {
                            value
                        };
                        attributes.push(quote!(#api::toggle_class(#token,#slot)));
                        continue;
                    }
                    let actual = name.strip_prefix("field:").unwrap_or(name);
                    if emitted_names.contains(&actual) {
                        return Err(syn::Error::new(
                            attr.span,
                            "duplicate static/dynamic attribute",
                        ));
                    }
                    emitted_names.push(actual);
                    let literal_name = LitStr::new(actual, attr.span);
                    if name.starts_with("field:") {
                        let allowed = matches!(actual, "class" | "title" | "aria-label")
                            || (actual == "href" && tag == "a");
                        if self.live || !allowed {
                            return Err(syn::Error::new(
                                attr.span,
                                "field:class/title/aria-label (and field:href on <a>) is a template! declaration",
                            ));
                        }
                        attributes.push(quote!(#api::bind_attr(#literal_name,#value)));
                        continue;
                    }
                    if let Value::Expr(expr) = &attr.value {
                        let allowed = matches!(actual, "class" | "title" | "aria-label")
                            || (actual == "href" && tag == "a");
                        if !self.live || !allowed {
                            return Err(syn::Error::new(
                                attr.span,
                                "dynamic attributes support class, title, aria-label, and <a href> in view!",
                            ));
                        }
                        let slot = self.slot("Field")?;
                        self.bind(&slot, expr);
                        attributes.push(quote!(#api::bind_attr(#literal_name,#slot)));
                        continue;
                    }
                    if (!matches!(
                        actual,
                        "id" | "class"
                            | "role"
                            | "title"
                            | "type"
                            | "disabled"
                            | "href"
                            | "data-glory-route"
                    ) && !actual.starts_with("aria-"))
                        || !actual.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
                    {
                        return Err(syn::Error::new(
                            attr.span,
                            "unsupported static HTML attribute",
                        ));
                    }
                    if (actual == "disabled" && tag != "button")
                        || (actual == "data-glory-route"
                            && (tag != "a"
                                || matches!(&attr.value, Value::Literal(v) if !v.value().is_empty())))
                        || (matches!(attr.value, Value::Flag)
                            && !matches!(actual, "disabled" | "data-glory-route"))
                    {
                        return Err(syn::Error::new(
                            attr.span,
                            "boolean attribute requires button disabled or anchor data-glory-route",
                        ));
                    }
                    if actual == "href"
                        && (tag != "a"
                            || !matches!(&attr.value, Value::Literal(v) if glory_href::valid_href(&v.value())))
                    {
                        return Err(syn::Error::new(
                            attr.span,
                            "anchor href requires a relative or http/https/mailto/tel URL",
                        ));
                    }
                    if actual == "type"
                        && (tag != "button"
                            || !matches!(&attr.value,Value::Literal(v) if v.value()=="button"))
                    {
                        return Err(syn::Error::new(
                            attr.span,
                            "only type=\"button\" is supported",
                        ));
                    }
                    self.bytes += actual.len();
                    if let Value::Literal(v) = &attr.value {
                        self.bytes += v.value().len();
                    }
                    attributes.push(quote!(#api::attr(#literal_name,#value)));
                }
                let nodes = self.emit_nodes(children, Some(&tag), in_button || tag == "button")?;
                let name = LitStr::new(&tag, path.span());
                Ok(
                    quote_spanned!(path.span()=>#api::element(#name,&[#(#attributes),*],&[#(#nodes),*])),
                )
            }
        }
    }
}
fn expand(input: Input, live: bool) -> syn::Result<Tokens> {
    let api = input.api.clone();
    let mut emitter = Emitter {
        api: input.api,
        live,
        actions: Vec::new(),
        slots: 0,
        count: 0,
        bytes: 0,
    };
    if live && let Some(widgets) = emitter.widget_sequence(&input.nodes)? {
        return Ok(widgets);
    }
    let nodes = emitter.emit_nodes(&input.nodes, None, false)?;
    if nodes.is_empty() {
        return Err(syn::Error::new(Span::call_site(), "empty XML view"));
    }
    if emitter.bytes > 65536 {
        return Err(syn::Error::new(
            Span::call_site(),
            "XML template exceeds 64 KiB static text",
        ));
    }
    let template = quote!(#api::Template::new(&[#(#nodes),*]));
    if !live {
        return Ok(template);
    }
    let view = bind_view_actions(&api, &emitter.actions);
    Ok(quote!({static __GLORY_TEMPLATE:#api::Template=#template;#view}))
}

fn bind_view_actions(api: &Tokens, actions: &[Tokens]) -> Tokens {
    // Keep short inline chains. For dense views, splitting also bounds the
    // depth of the tuple implementations the Rust compiler must evaluate.
    if actions.len() <= 16 {
        return quote!(#api::view(&__GLORY_TEMPLATE)#(#actions)*);
    }
    let (left, right) = actions.split_at(actions.len() / 2);
    let left = bind_view_actions(api, left);
    let right = bind_view_actions(api, right);
    quote!((#left).__merge_generated_actions(#right))
}
fn recover_xml_probes(
    stream: proc_macro2::TokenStream,
    api: &Tokens,
    live: bool,
    depth: usize,
    probes: &mut Vec<Tokens>,
) {
    use proc_macro2::{Delimiter, TokenTree};
    if depth > 64 {
        return;
    }
    let tokens: Vec<TokenTree> = stream.into_iter().collect();
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            TokenTree::Group(group) if group.delimiter() == Delimiter::Brace => {
                let inner = group.stream();
                probes.push(quote!({ let _ = { #inner }; }));
                i += 1;
            }
            TokenTree::Punct(p) if p.as_char() == '<' => {
                i += 1;
                if i >= tokens.len() {
                    break;
                }
                // Closing tag `</...>` or fragment `<>`
                if matches!(&tokens[i], TokenTree::Punct(p) if p.as_char() == '/' || p.as_char() == '>')
                {
                    while i < tokens.len()
                        && !matches!(&tokens[i], TokenTree::Punct(p) if p.as_char() == '>')
                    {
                        i += 1;
                    }
                    i += 1;
                    continue;
                }
                // Optional `<{factory} ...>` or `<Path::Tag ...>`
                let mut factory_tokens: Option<Tokens> = None;
                let mut tag_tokens = Tokens::new();
                let mut is_widget;
                if let TokenTree::Group(group) = &tokens[i]
                    && group.delimiter() == Delimiter::Brace
                {
                    let inner = group.stream();
                    if syn::parse2::<syn::Block>(quote!({ #inner })).is_ok() {
                        factory_tokens = Some(quote!({ #inner }));
                    } else {
                        probes.push(quote!({ #inner }));
                    }
                    is_widget = true;
                    i += 1;
                } else if let TokenTree::Ident(first) = &tokens[i] {
                    let first_str = first.to_string();
                    is_widget = first_str.starts_with(char::is_uppercase);
                    first.to_tokens(&mut tag_tokens);
                    i += 1;
                    while i + 2 < tokens.len()
                        && matches!(&tokens[i], TokenTree::Punct(p) if p.as_char() == ':')
                        && matches!(&tokens[i + 1], TokenTree::Punct(p) if p.as_char() == ':')
                        && matches!(&tokens[i + 2], TokenTree::Ident(_))
                    {
                        is_widget = true;
                        tokens[i].to_tokens(&mut tag_tokens);
                        tokens[i + 1].to_tokens(&mut tag_tokens);
                        tokens[i + 2].to_tokens(&mut tag_tokens);
                        i += 3;
                    }
                } else {
                    continue;
                }

                let tag_str = tag_tokens.to_string().replace(' ', "");
                let plain_widget = live
                    && is_widget
                    && !matches!(tag_str.as_str(), "Each" | "Show" | "Content")
                    && (factory_tokens.is_some() || !tag_tokens.is_empty());
                let mut widget_init = factory_tokens.clone().unwrap_or_else(
                    || quote!(<#tag_tokens as ::core::default::Default>::default()),
                );
                let mut widget_setters = Vec::new();
                let mut build_widget_probe = plain_widget
                    && (factory_tokens.is_some() || syn::parse2::<syn::Path>(tag_tokens).is_ok());

                // Scan attributes until `>`, `/`, or another `<`
                while i < tokens.len() {
                    if let TokenTree::Punct(p) = &tokens[i]
                        && matches!(p.as_char(), '>' | '/' | '<')
                    {
                        break;
                    }
                    let TokenTree::Ident(attr_first) = &tokens[i] else {
                        if let TokenTree::Group(g) = &tokens[i]
                            && g.delimiter() == Delimiter::Brace
                        {
                            let inner = g.stream();
                            probes.push(quote!({ #inner }));
                        }
                        i += 1;
                        continue;
                    };
                    let span = attr_first.span();
                    let mut name = attr_first.to_string();
                    i += 1;
                    while i + 1 < tokens.len()
                        && matches!(&tokens[i], TokenTree::Punct(p) if matches!(p.as_char(), '-' | ':'))
                        && matches!(&tokens[i + 1], TokenTree::Ident(_))
                    {
                        if let (TokenTree::Punct(sep), TokenTree::Ident(part)) =
                            (&tokens[i], &tokens[i + 1])
                        {
                            name.push(sep.as_char());
                            name.push_str(&part.to_string());
                        }
                        i += 2;
                    }
                    if i < tokens.len()
                        && matches!(&tokens[i], TokenTree::Punct(p) if p.as_char() == '=')
                    {
                        i += 1;
                        if i < tokens.len() {
                            match &tokens[i] {
                                TokenTree::Group(group)
                                    if group.delimiter() == Delimiter::Brace =>
                                {
                                    let inner = group.stream();
                                    let parsed_ok =
                                        syn::parse2::<syn::Block>(quote!({ #inner })).is_ok();
                                    if build_widget_probe && parsed_ok {
                                        if name == "init" && factory_tokens.is_none() {
                                            widget_init = quote!({ #inner });
                                        } else if let Some(ev) = name.strip_prefix("on:")
                                            && let Ok(mut ev_ident) = syn::parse_str::<Ident>(ev)
                                        {
                                            ev_ident.set_span(span);
                                            widget_setters.push(quote_spanned!(span=> .on(#api::events::#ev_ident, { #inner })));
                                        } else {
                                            let method =
                                                if name == "children" { "fill" } else { &name };
                                            if let Ok(mut m_ident) = syn::parse_str::<Ident>(method)
                                            {
                                                m_ident.set_span(span);
                                                widget_setters.push(
                                                    quote_spanned!(span=> .#m_ident({ #inner })),
                                                );
                                            } else {
                                                probes.push(quote!({ let _ = { #inner }; }));
                                            }
                                        }
                                    } else {
                                        build_widget_probe = false;
                                        probes.push(quote!({ #inner }));
                                    }
                                    i += 1;
                                }
                                TokenTree::Literal(lit) => {
                                    if build_widget_probe {
                                        let method =
                                            if name == "children" { "fill" } else { &name };
                                        if !name.starts_with("on:")
                                            && name != "init"
                                            && let Ok(mut m_ident) = syn::parse_str::<Ident>(method)
                                        {
                                            m_ident.set_span(span);
                                            widget_setters
                                                .push(quote_spanned!(span=> .#m_ident(#lit)));
                                        }
                                    }
                                    i += 1;
                                }
                                _ => {}
                            }
                        }
                    } else if build_widget_probe
                        && !name.contains(':')
                        && !name.contains('-')
                        && name != "init"
                        && let Ok(mut m_ident) = syn::parse_str::<Ident>(&name)
                    {
                        m_ident.set_span(span);
                        widget_setters.push(quote_spanned!(span=> .#m_ident()));
                    }
                }
                if build_widget_probe {
                    probes.push(quote!({ let _ = (#widget_init) #(#widget_setters)*; }));
                }
                if i < tokens.len()
                    && matches!(&tokens[i], TokenTree::Punct(p) if p.as_char() == '/')
                {
                    i += 1;
                }
                if i < tokens.len()
                    && matches!(&tokens[i], TokenTree::Punct(p) if p.as_char() == '>')
                {
                    i += 1;
                }
            }
            TokenTree::Group(group) => {
                recover_xml_probes(group.stream(), api, live, depth + 1, probes);
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
}

fn recover_view(input: Tokens, live: bool, error: syn::Error) -> Tokens {
    struct Header {
        api: Tokens,
        rest: Tokens,
    }
    impl Parse for Header {
        fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
            let content;
            parenthesized!(content in input);
            let api = content.parse()?;
            input.parse::<Token![;]>()?;
            let rest = input.parse()?;
            Ok(Self { api, rest })
        }
    }
    let errors = error.into_compile_error();
    let Ok(header) = syn::parse2::<Header>(input) else {
        return quote!({#errors});
    };
    let api = header.api;
    let mut probes = Vec::new();
    recover_xml_probes(header.rest, &api, live, 0, &mut probes);
    if live {
        let probe_block = (!probes.is_empty()).then(|| {
            quote! {
                #[allow(unreachable_code, unused_variables, unused_must_use, clippy::all)]
                if false {
                    let _ = || {
                        #(#probes)*
                    };
                }
            }
        });
        quote!({
            #errors
            #probe_block
            #api::empty()
        })
    } else {
        let probe_block = (!probes.is_empty()).then(|| {
            quote! {
                #[allow(unreachable_code, unused_variables, unused_must_use, clippy::all)]
                const _: fn() = || {
                    #(#probes)*
                };
            }
        });
        quote!({
            #errors
            #probe_block
            #api::Template::new(&[])
        })
    }
}

fn run(input: TokenStream, live: bool) -> TokenStream {
    let raw: Tokens = input.clone().into();
    syn::parse::<Input>(input)
        .and_then(|i| expand(i, live))
        .unwrap_or_else(|e| recover_view(raw, live, e))
        .into()
}
#[proc_macro]
pub fn expand_view(input: TokenStream) -> TokenStream {
    run(input, true)
}
#[proc_macro]
pub fn expand_template(input: TokenStream) -> TokenStream {
    run(input, false)
}
#[proc_macro]
pub fn expand_field(input: TokenStream) -> TokenStream {
    struct RawField {
        rest: Tokens,
    }
    impl Parse for RawField {
        fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
            let api;
            parenthesized!(api in input);
            let _: Tokens = api.parse()?;
            input.parse::<Token![;]>()?;
            Ok(Self {
                rest: input.parse()?,
            })
        }
    }
    let raw: Tokens = input.into();
    let Ok(parsed) = syn::parse2::<RawField>(raw) else {
        return syn::Error::new(Span::call_site(), "invalid field! invocation")
            .into_compile_error()
            .into();
    };
    let rest = parsed.rest;
    let result = syn::parse2::<Expr>(rest.clone()).and_then(|expr| {
        let Expr::Field(expr) = expr else {
            return Err(syn::Error::new(
                Span::call_site(),
                "field! requires handle.named_field",
            ));
        };
        let syn::Member::Named(member) = expr.member else {
            return Err(syn::Error::new(
                expr.span(),
                "field! requires a named struct field",
            ));
        };
        let name = LitStr::new(&member.to_string(), member.span());
        let base = expr.base;
        Ok(quote!({let __glory_field_base=&#base;__glory_field_base.field(#name,|__value|&__value.#member,|__value|&mut __value.#member)}))
    });
    result
        .unwrap_or_else(|e| {
            let err = e.into_compile_error();
            if rest.is_empty() {
                err
            } else {
                quote!({
                    #err
                    #[allow(unreachable_code, unused_variables, unused_must_use, clippy::all)]
                    if false {
                        let _ = || { #rest };
                    }
                })
            }
        })
        .into()
}
mod widget;
#[proc_macro_attribute]
pub fn widget(args: TokenStream, item: TokenStream) -> TokenStream {
    let args_tokens: Tokens = args.into();
    let item_tokens: Tokens = item.into();
    match widget::expand(args_tokens, item_tokens.clone()) {
        Ok(expanded) => expanded.into(),
        Err(error) => {
            let err = error.into_compile_error();
            if syn::parse2::<syn::ItemFn>(item_tokens.clone()).is_err() {
                quote! {
                    #err
                    #item_tokens
                }
                .into()
            } else {
                err.into()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(code: &str, live: bool) -> syn::Result<Tokens> {
        expand(syn::parse_str(code)?, live)
    }
    #[test]
    fn href_literals_templates_and_runtime_slots_share_the_same_policy() {
        use glory_html::display::Frame;
        use glory_html::view::{Field, Template, attr, bind_attr, element};

        static DYNAMIC: Template = Template::new(&[element(
            "a",
            &[bind_attr("href", Field::new("target"))],
            &[],
        )]);
        // Literal attributes in handwritten templates require static storage.
        macro_rules! cases {
            ($($href:literal => $allowed:literal),* $(,)?) => {
                &[$(($href, $allowed, &[element("a", &[attr("href", $href)], &[])])),*]
            };
        }
        static CASES: &[(&str, bool, &[glory_html::view::Node])] = cases! {
            "" => true,
            "../guide" => true,
            "guide%3Apart" => true,
            "guide/path:part" => true,
            "?next=custom:value" => true,
            "#section:id" => true,
            "//example.test" => true,
            "http://example.test" => true,
            "HTTPS://example.test/" => true,
            "mailto:hello@example.test" => true,
            "tel:+123" => true,
            "data:text/html,test" => false,
            "javaScript:alert(1)" => false,
            "http:relative" => false,
            "https://" => false,
            "mailto:" => false,
            "tel:" => false,
            "guide with spaces" => false,
            "path\u{a0}name" => false,
            "a\nb" => false,
            "a\0b" => false,
            "foo\\bar" => false,
        };
        let frame = Frame::new(&DYNAMIC).unwrap();
        for &(href, allowed, roots) in CASES {
            let xml = format!("(api);<a href={href:?}></a>");
            for live in [false, true] {
                let expansion = parse(&xml, live);
                assert_eq!(expansion.is_ok(), allowed, "{xml}");
                if let Err(error) = expansion {
                    assert_eq!(
                        error.to_string(),
                        "anchor href requires a relative or http/https/mailto/tel URL"
                    );
                }
            }
            assert_eq!(Template::new(roots).compile().is_ok(), allowed, "{href:?}");
            let before = frame.value(0).unwrap();
            assert_eq!(frame.text(0, href.into()).is_ok(), allowed, "{href:?}");
            if !allowed {
                assert_eq!(frame.value(0).unwrap(), before);
            }
        }
    }

    #[test]
    fn rejects_bad_xml_content_and_unsupported_features() {
        for xml in [
            r#"(api);<div></span>"#,
            r#"(api);<button><button/></button>"#,
            r#"(api);<span><div/></span>"#,
            r#"(api);<input/>"#,
            r#"(api);<div class="a" class={c}/>"#,
            r#"(api);<button on:mouseover={f}/>"#,
            r#"(api);<div children={O}><span/></div>"#,
            r#"(api);<span><Counter/></span>"#,
        ] {
            assert!(parse(xml, true).is_err(), "{xml}");
        }
    }
    #[test]
    fn static_templates_have_no_binding_actions_and_live_inputs_have_one_each() {
        let static_xml = parse(r#"(api);<div class="a"><span>"hi"</span></div>"#, true)
            .unwrap()
            .to_string();
        assert!(!static_xml.contains(". bind"));
        assert!(static_xml.contains("static __GLORY_TEMPLATE"));
        let live=parse(r#"(api);<div class={class}><span>{move || count.get()*2}</span><button on:click={click}>"+"</button></div>"#,true).unwrap().to_string();
        assert_eq!(live.matches(". bind").count(), 1);
        assert_eq!(live.matches(". watch").count(), 1);
        assert_eq!(live.matches(". on_click").count(), 1);
    }
    #[test]
    fn recovery_preserves_partial_widget_chains_and_incomplete_expressions_with_compile_error() {
        let raw: Tokens = r#"(api);<div><Counter initial={state.count}/><span>{state.}</span>"#
            .parse()
            .unwrap();
        let Err(err) = syn::parse2::<Input>(raw.clone()) else {
            panic!("expected parse error");
        };
        let recovered = recover_view(raw, true, err).to_string();
        assert!(recovered.contains("compile_error !"));
        assert!(recovered.contains("Counter"));
        assert!(recovered.contains(". initial"));
        assert!(recovered.contains("state . count"));
        assert!(recovered.contains("state ."));
        assert!(recovered.contains("api :: empty ()"));

        let tmpl_raw: Tokens = r#"(api);<div><field slot={SLOT}"#.parse().unwrap();
        let Err(tmpl_err) = syn::parse2::<Input>(tmpl_raw.clone()) else {
            panic!("expected parse error");
        };
        let tmpl_recovered = recover_view(tmpl_raw, false, tmpl_err).to_string();
        assert!(tmpl_recovered.contains("compile_error !"));
        assert!(tmpl_recovered.contains("SLOT"));
        assert!(tmpl_recovered.contains("Template :: new"));
    }
}
