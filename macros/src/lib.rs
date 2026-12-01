//! The macros behind `unscripted-ui`. Use them through that crate.

use proc_macro::TokenStream;
use quote::quote;
use syn::spanned::Spanned;
use syn::{
    Data, DeriveInput, Fields, FnArg, ImplItem, ItemImpl, LitStr, Pat, Type, Visibility, parse_macro_input,
};

/// `#[derive(Component)]` with `#[component(view = "components.todos")]`: the template the
/// component renders, and its `pub` fields as the ones `u-model` may set.
///
/// - `#[component(layout = "layouts.app")]`: the layout a full-page component renders in.
/// - `#[url]` on a field: kept in the page's query string, and read from it when the component
///   mounts as a page or with `unscripted_ui::mount`.
/// - `#[reactive]` on a field: when the parent renders again with a different value for it, the
///   child takes the new value.
///
/// Field names follow `#[serde(rename)]` and `#[serde(rename_all)]`, and `#[serde(skip)]`
/// fields are left out.
#[proc_macro_derive(Component, attributes(component, url, reactive))]
pub fn derive_component(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match component(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn component(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let mut view: Option<LitStr> = None;
    let mut layout = LitStr::new("layouts.app", input.ident.span());
    for attr in input.attrs.iter().filter(|attr| attr.path().is_ident("component")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("view") {
                view = Some(meta.value()?.parse()?);
            } else if meta.path.is_ident("layout") {
                layout = meta.value()?.parse()?;
            } else {
                return Err(meta.error("expected `view = \"...\"` or `layout = \"...\"`"));
            }
            Ok(())
        })?;
    }
    let view = view.ok_or_else(|| {
        syn::Error::new(input.ident.span(), "name the component's template: #[component(view = \"components.name\")]")
    })?;
    let rename_all = serde_value(&input.attrs, "rename_all")?;

    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(input.ident.span(), "a component is a struct"));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new(input.ident.span(), "a component's fields need names"));
    };

    let (mut writable, mut url, mut reactive) = (Vec::new(), Vec::new(), Vec::new());
    for field in &fields.named {
        if serde_flag(&field.attrs, &["skip", "skip_serializing", "skip_deserializing"])? {
            continue;
        }
        let ident = field.ident.as_ref().unwrap().to_string();
        let ident = ident.strip_prefix("r#").unwrap_or(&ident).to_owned();
        let name = match serde_value(&field.attrs, "rename")? {
            Some(name) => name,
            None => rename(&ident, rename_all.as_deref()),
        };
        if matches!(field.vis, Visibility::Public(_)) {
            writable.push(name.clone());
        }
        if field.attrs.iter().any(|attr| attr.path().is_ident("url")) {
            url.push(name.clone());
        }
        if field.attrs.iter().any(|attr| attr.path().is_ident("reactive")) {
            reactive.push(name);
        }
    }

    let name = &input.ident;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics ::unscripted_ui::Component for #name #type_generics #where_clause {
            const VIEW: &'static str = #view;
            const LAYOUT: &'static str = #layout;
            const WRITABLE: &'static [&'static str] = &[#(#writable),*];
            const URL: &'static [&'static str] = &[#(#url),*];
            const REACTIVE: &'static [&'static str] = &[#(#reactive),*];
        }
    })
}

/// The string value of `#[serde(key = "...")]`, if the attributes have one.
fn serde_value(attrs: &[syn::Attribute], key: &str) -> syn::Result<Option<String>> {
    let mut found = None;
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident(key) {
                if let Ok(value) = meta.value() {
                    found = Some(value.parse::<LitStr>()?.value());
                }
            } else if meta.input.peek(syn::Token![=]) {
                let _: syn::Expr = meta.value()?.parse()?;
            } else if meta.input.peek(syn::token::Paren) {
                let _ = meta.parse_nested_meta(|nested| {
                    if nested.input.peek(syn::Token![=]) {
                        let _: syn::Expr = nested.value()?.parse()?;
                    }
                    Ok(())
                });
            }
            Ok(())
        })?;
    }
    Ok(found)
}

/// Whether `#[serde(...)]` has one of these bare flags.
fn serde_flag(attrs: &[syn::Attribute], flags: &[&str]) -> syn::Result<bool> {
    let mut found = false;
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            if flags.iter().any(|flag| meta.path.is_ident(flag)) && !meta.input.peek(syn::Token![=]) {
                found = true;
            } else if meta.input.peek(syn::Token![=]) {
                let _: syn::Expr = meta.value()?.parse()?;
            } else if meta.input.peek(syn::token::Paren) {
                let _ = meta.parse_nested_meta(|nested| {
                    if nested.input.peek(syn::Token![=]) {
                        let _: syn::Expr = nested.value()?.parse()?;
                    }
                    Ok(())
                });
            }
            Ok(())
        })?;
    }
    Ok(found)
}

/// A snake_case field name as serde's `rename_all` writes it.
fn rename(field: &str, rule: Option<&str>) -> String {
    let words: Vec<&str> = field.split('_').filter(|word| !word.is_empty()).collect();
    let capitalize = |word: &str| {
        let mut chars = word.chars();
        chars.next().map(|first| first.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
    };
    match rule {
        Some("lowercase") => field.to_lowercase(),
        Some("UPPERCASE") => field.to_uppercase(),
        Some("PascalCase") => words.iter().map(|word| capitalize(word)).collect(),
        Some("camelCase") => words
            .iter()
            .enumerate()
            .map(|(index, word)| if index == 0 { (*word).to_owned() } else { capitalize(word) })
            .collect(),
        Some("SCREAMING_SNAKE_CASE") => field.to_uppercase(),
        Some("kebab-case") => field.replace('_', "-"),
        Some("SCREAMING-KEBAB-CASE") => field.replace('_', "-").to_uppercase(),
        _ => field.to_owned(),
    }
}

/// `#[actions]` on a component's `impl` block: its `pub async fn`s become actions the browser
/// calls by name. Their arguments come from the browser as JSON, except a `&Request` argument,
/// which is the update request.
///
/// `pub async fn mount(&mut self)`, which may also take `&Request` and return a `Result`, isn't
/// an action: it runs once, after a component's props are set, when it mounts as a page, lazily,
/// or with `unscripted_ui::mount`.
///
/// `async fn updated(&mut self, field: &str)`, which may also take `&Request`, isn't an action
/// either: it runs after `u-model` changes a field, with the field's name, before any actions.
///
/// `#[stream]` on an action lets it call `unscripted_ui::stream`, sending text to the page while
/// it runs.
///
/// `#[on("saved")]` on an action calls it when a component on the page dispatches `saved`, with
/// the event's payload as its argument. `#[on(private = "orders.{order_id}", event =
/// "OrderShipped")]` calls it when the event is broadcast on that channel (`public`, `private` or
/// `presence`). `{field}` is filled from the component's state.
#[proc_macro_attribute]
pub fn actions(_args: TokenStream, input: TokenStream) -> TokenStream {
    let mut item = parse_macro_input!(input as ItemImpl);
    let listeners = match take_listeners(&mut item) {
        Ok(listeners) => listeners,
        Err(error) => {
            let error = error.to_compile_error();
            return quote!(#item #error).into();
        }
    };
    match actions_impl(&item, &listeners) {
        Ok(tokens) => quote!(#item #tokens).into(),
        Err(error) => {
            let error = error.to_compile_error();
            quote!(#item #error).into()
        }
    }
}

/// An `#[on(...)]` listener: channel kind, channel, event, and the action it calls.
struct Listener {
    kind: String,
    channel: LitStr,
    event: LitStr,
    method: String,
}

/// Removes the `#[on(...)]` attributes from the impl's methods, since `on` isn't a real
/// attribute, and returns what they say.
fn take_listeners(item: &mut ItemImpl) -> syn::Result<Vec<Listener>> {
    let mut listeners = Vec::new();
    for impl_item in &mut item.items {
        let ImplItem::Fn(method) = impl_item else { continue };
        let is_action = matches!(method.vis, Visibility::Public(_)) && method.sig.asyncness.is_some();
        let mut kept = Vec::new();
        for attr in std::mem::take(&mut method.attrs) {
            if attr.path().is_ident("stream") {
                if !is_action {
                    return Err(syn::Error::new(attr.span(), "#[stream] goes on an action: a `pub async fn`"));
                }
                listeners.push(Listener {
                    kind: "stream".into(),
                    channel: LitStr::new("", attr.span()),
                    event: LitStr::new("", attr.span()),
                    method: method.sig.ident.to_string(),
                });
                continue;
            }
            if !attr.path().is_ident("on") {
                kept.push(attr);
                continue;
            }
            if !is_action {
                return Err(syn::Error::new(attr.span(), "#[on] goes on an action: a `pub async fn`"));
            }
            // `#[on("saved")]`: an event dispatched by a component on the page.
            if let Ok(event) = attr.parse_args::<LitStr>() {
                listeners.push(Listener {
                    kind: "event".into(),
                    channel: LitStr::new("", event.span()),
                    event,
                    method: method.sig.ident.to_string(),
                });
                continue;
            }
            let mut channel: Option<(String, LitStr)> = None;
            let mut event: Option<LitStr> = None;
            attr.parse_nested_meta(|meta| {
                let key = meta.path.get_ident().map(ToString::to_string).unwrap_or_default();
                match key.as_str() {
                    "public" | "private" | "presence" => channel = Some((key, meta.value()?.parse()?)),
                    "event" => event = Some(meta.value()?.parse()?),
                    _ => return Err(meta.error("expected `public`, `private`, `presence` or `event`")),
                }
                Ok(())
            })?;
            let (Some((kind, channel)), Some(event)) = (channel, event) else {
                return Err(syn::Error::new(
                    attr.span(),
                    "#[on] needs an event, as in #[on(\"saved\")], or a channel and an event, as in #[on(private = \"orders.{order_id}\", event = \"OrderShipped\")]",
                ));
            };
            listeners.push(Listener { kind, channel, event, method: method.sig.ident.to_string() });
        }
        method.attrs = kept;
    }
    Ok(listeners)
}

fn actions_impl(item: &ItemImpl, listeners: &[Listener]) -> syn::Result<proc_macro2::TokenStream> {
    let mut arms = Vec::new();
    let mut mount = None;
    let mut updated = None;
    for impl_item in &item.items {
        let ImplItem::Fn(method) = impl_item else { continue };
        // `updated(&mut self, field: &str)`: a hook, whatever its visibility, never an action.
        if method.sig.ident == "updated" && method.sig.asyncness.is_some() {
            let mut passes = Vec::new();
            for input in method.sig.inputs.iter().skip(1) {
                match input {
                    FnArg::Typed(typed) if is_request(&typed.ty) => passes.push(quote!(__request)),
                    FnArg::Typed(_) => passes.push(quote!(__field)),
                    FnArg::Receiver(_) => {}
                }
            }
            updated = Some(quote! {
                ::unscripted_ui::ActionResult::__into(self.updated(#(#passes),*).await)
            });
            continue;
        }
        let is_action = matches!(method.vis, Visibility::Public(_))
            && method.sig.asyncness.is_some()
            && matches!(method.sig.inputs.first(), Some(FnArg::Receiver(_)));
        if !is_action {
            continue;
        }

        let ident = &method.sig.ident;
        let name = ident.to_string();
        if name == "mount" {
            let mut passes = Vec::new();
            for input in method.sig.inputs.iter().skip(1) {
                match input {
                    FnArg::Typed(typed) if is_request(&typed.ty) => passes.push(quote!(__request)),
                    _ => return Err(syn::Error::new(input.span(), "`mount` may take only `&Request`")),
                }
            }
            mount = Some(quote! {
                ::unscripted_ui::ActionResult::__into(self.mount(#(#passes),*).await)
            });
            continue;
        }
        let mut position = 0usize;
        let mut reads = Vec::new();
        let mut passes = Vec::new();
        for (index, input) in method.sig.inputs.iter().skip(1).enumerate() {
            let FnArg::Typed(typed) = input else { continue };
            let local = syn::Ident::new(&format!("__arg{index}"), typed.pat.span());
            if is_request(&typed.ty) {
                passes.push(quote!(__request));
            } else {
                let ty = &typed.ty;
                if !matches!(*typed.pat, Pat::Ident(_) | Pat::Wild(_)) {
                    return Err(syn::Error::new(typed.pat.span(), "action arguments need plain names"));
                }
                reads.push(quote! {
                    let #local: #ty = ::unscripted_ui::__arg(__method, #position, __args.next().unwrap_or_default())?;
                });
                passes.push(quote!(#local));
                position += 1;
            }
        }

        arms.push(quote! {
            #name => {
                #(#reads)*
                ::unscripted_ui::ActionResult::__into(self.#ident(#(#passes),*).await)
            }
        });
    }

    let streaming = listeners.iter().filter(|listener| listener.kind == "stream").map(|listener| &listener.method);
    let listeners = listeners.iter().filter(|listener| listener.kind != "stream").map(
        |Listener { kind, channel, event, method }| {
            quote! {
                ::unscripted_ui::Listener { kind: #kind, channel: #channel, event: #event, method: #method }
            }
        },
    );
    let has_mount = mount.is_some();
    let updated = updated.unwrap_or_else(|| quote!(::std::result::Result::Ok(())));
    let mount = mount.unwrap_or_else(|| quote!(::std::result::Result::Ok(())));

    let self_ty = &item.self_ty;
    let (impl_generics, _, where_clause) = item.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics ::unscripted_ui::Actions for #self_ty #where_clause {
            const LISTENERS: &'static [::unscripted_ui::Listener] = &[#(#listeners),*];
            const STREAMING: &'static [&'static str] = &[#(#streaming),*];
            const HAS_MOUNT: bool = #has_mount;

            fn __updated<'a>(
                &'a mut self,
                __request: &'a ::unscripted_ui::__private::Request,
                __field: &'a str,
            ) -> ::unscripted_ui::BoxFuture<'a, ::unscripted_ui::__private::Result<()>> {
                let _ = (__request, __field);
                ::std::boxed::Box::pin(async move { #updated })
            }

            fn __mount<'a>(
                &'a mut self,
                __request: &'a ::unscripted_ui::__private::Request,
            ) -> ::unscripted_ui::BoxFuture<'a, ::unscripted_ui::__private::Result<()>> {
                let _ = __request;
                ::std::boxed::Box::pin(async move { #mount })
            }

            fn __call<'a>(
                &'a mut self,
                __request: &'a ::unscripted_ui::__private::Request,
                __method: &'a str,
                __args: ::std::vec::Vec<::unscripted_ui::__private::Value>,
            ) -> ::unscripted_ui::BoxFuture<'a, ::unscripted_ui::__private::Result<()>> {
                let _ = __request;
                ::std::boxed::Box::pin(async move {
                    #[allow(unused_mut, unused_variables)]
                    let mut __args = __args.into_iter();
                    match __method {
                        #(#arms)*
                        _ => ::std::result::Result::Err(::unscripted_ui::__no_such_action(__method)),
                    }
                })
            }
        }
    })
}

/// Whether the argument is `&Request` (or `&laravel::http::Request`).
fn is_request(ty: &Type) -> bool {
    let Type::Reference(reference) = ty else { return false };
    let Type::Path(path) = &*reference.elem else { return false };
    path.path.segments.last().is_some_and(|segment| segment.ident == "Request")
}
