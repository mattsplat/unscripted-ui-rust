//! The macros behind `unscripted-ui`. Use them through that crate.
//!
//! The same source is compiled twice: for the browser (`target_arch = "wasm32"`) and for the
//! server. These macros write what each side needs, under `#[cfg]`s.

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{
    Data, DeriveInput, Fields, FnArg, ImplItem, ItemFn, ItemImpl, LitStr, Pat, ReturnType, Visibility,
    parse_macro_input, parse_quote,
};

/// `#[derive(Component)]` with `#[component(template = "templates/counter.html")]`.
///
/// - `template`: relative to the crate's `Cargo.toml`, compiled into both builds.
/// - `name`: its name on the page and in `component("...")`; the struct's name in snake case
///   unless given.
/// - `layout`: the Laravel view `page::<C>` renders it in (`layouts.app` unless given), which
///   outputs it with `{{ slot }}`.
/// - `#[url]` on a field: kept in the address bar's query string, and read from it when the
///   component mounts on the server.
/// - `#[reactive]` on a field: a child takes its parent's new value for it on each render.
#[proc_macro_derive(Component, attributes(component, url, reactive))]
pub fn derive_component(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match component(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn component(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let mut template: Option<LitStr> = None;
    let mut name: Option<LitStr> = None;
    let mut layout = LitStr::new("layouts.app", input.ident.span());
    for attr in input.attrs.iter().filter(|attr| attr.path().is_ident("component")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("template") {
                template = Some(meta.value()?.parse()?);
            } else if meta.path.is_ident("name") {
                name = Some(meta.value()?.parse()?);
            } else if meta.path.is_ident("layout") {
                layout = meta.value()?.parse()?;
            } else {
                return Err(meta.error("expected `template`, `name` or `layout`"));
            }
            Ok(())
        })?;
    }
    let template = template.ok_or_else(|| {
        syn::Error::new(
            input.ident.span(),
            "name the component's template, relative to Cargo.toml: #[component(template = \"templates/counter.html\")]",
        )
    })?;
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(input.ident.span(), "a component is a struct with named fields"));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new(input.ident.span(), "a component is a struct with named fields"));
    };
    let (mut url, mut reactive) = (Vec::new(), Vec::new());
    for field in &fields.named {
        let ident = field.ident.as_ref().unwrap();
        let field_name = ident.unraw().to_string();
        if field_name == "error" || field_name == "errors" {
            return Err(syn::Error::new(
                ident.span(),
                format!(
                    "a component can't have a field called `{field_name}`: its template's `error(\"field\")` and `errors` are the field errors. Rename it"
                ),
            ));
        }
        if field.attrs.iter().any(|attr| attr.path().is_ident("url")) {
            url.push(field_name.clone());
        }
        if field.attrs.iter().any(|attr| attr.path().is_ident("reactive")) {
            reactive.push(field_name);
        }
    }
    let name = name.map(|name| name.value()).unwrap_or_else(|| snake(&input.ident.to_string()));
    let ident = &input.ident;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics ::unscripted_ui::Component for #ident #type_generics #where_clause {
            const NAME: &'static str = #name;
            const TEMPLATE: &'static str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", #template));
            const LAYOUT: &'static str = #layout;
            const URL: &'static [&'static str] = &[#(#url),*];
            const REACTIVE: &'static [&'static str] = &[#(#reactive),*];
        }

        #[cfg(not(target_arch = "wasm32"))]
        ::unscripted_ui::__private::inventory::submit! {
            ::unscripted_ui::__private::Kind::of::<#ident>()
        }
    })
}

/// `TodoList` is `todo_list`. A run of capitals is one word (`HTMLPreview` is `html_preview`),
/// and a capital after a digit stays with it (`Outpost2D` is `outpost2d`) unless it starts a
/// word (`Vec3Field` is `vec3_field`).
fn snake(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (index, &c) in chars.iter().enumerate() {
        if c.is_uppercase() && index > 0 {
            let previous = chars[index - 1];
            let next_is_lower = chars.get(index + 1).is_some_and(|n| n.is_lowercase());
            if previous.is_lowercase() || ((previous.is_uppercase() || previous.is_ascii_digit()) && next_is_lower) {
                out.push('_');
            }
        }
        out.extend(c.to_lowercase());
    }
    out
}

/// `#[actions]` on a component's `impl` block.
///
/// - Its `pub fn`s and `pub async fn`s are **actions**, which the page calls by name
///   (`u-on:click="increment"`), in the browser. Their arguments come from the page as JSON.
/// - `async fn mount(&mut self)` is a **hook** that runs **on the server**, before the first
///   render (with `unscripted_ui::mount`, `page::<C>`, or a lazy child). It's left out of the
///   browser build, so it may use server-only code.
/// - `fn updated(&mut self, field: &str)`, or `async fn`, is a **hook** that runs in the
///   browser after `u-model` changes a field, with its path (`"form.email"`).
/// - `#[on("saved")]` calls an action when a component on the page dispatches `saved`;
///   `#[on(changed = "todos")]` when the server says `todos` changed; `#[on(push = "rooms.{id}")]`
///   with what the server publishes there. `{field}` is filled from the component's state.
#[proc_macro_attribute]
pub fn actions(_args: TokenStream, input: TokenStream) -> TokenStream {
    let mut item = parse_macro_input!(input as ItemImpl);
    let listeners = match prepare(&mut item) {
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

struct Listener {
    kind: String,
    topic: LitStr,
    method: String,
}

fn is_action(method: &syn::ImplItemFn) -> bool {
    matches!(method.vis, Visibility::Public(_))
        && matches!(method.sig.inputs.first(), Some(FnArg::Receiver(_)))
        && method.sig.ident != "mount"
        && method.sig.ident != "updated"
}

/// Removes the `#[on(...)]` attributes, since `on` isn't a real attribute, and keeps `mount` out
/// of the browser build.
fn prepare(item: &mut ItemImpl) -> syn::Result<Vec<Listener>> {
    let mut listeners = Vec::new();
    for impl_item in &mut item.items {
        let ImplItem::Fn(method) = impl_item else { continue };
        if method.sig.ident == "mount" {
            method.attrs.push(parse_quote!(#[cfg(not(target_arch = "wasm32"))]));
        }
        let action = is_action(method);
        let mut kept = Vec::new();
        for attr in std::mem::take(&mut method.attrs) {
            if !attr.path().is_ident("on") {
                kept.push(attr);
                continue;
            }
            if !action {
                return Err(syn::Error::new(attr.span(), "#[on] goes on an action: a `pub fn` that takes `&mut self`"));
            }
            let name = method.sig.ident.to_string();
            if let Ok(event) = attr.parse_args::<LitStr>() {
                listeners.push(Listener { kind: "event".into(), topic: event, method: name });
                continue;
            }
            let mut found = None;
            attr.parse_nested_meta(|meta| {
                let key = meta.path.get_ident().map(ToString::to_string).unwrap_or_default();
                if key == "push" || key == "changed" {
                    found = Some((key, meta.value()?.parse::<LitStr>()?));
                    Ok(())
                } else {
                    Err(meta.error("expected `push = \"topic\"`, `changed = \"topic\"`, or an event's name: #[on(\"saved\")]"))
                }
            })?;
            let (kind, topic) = found.ok_or_else(|| syn::Error::new(attr.span(), "#[on] needs an event, `push` or `changed`"))?;
            listeners.push(Listener { kind, topic, method: name });
        }
        method.attrs = kept;
    }
    Ok(listeners)
}

fn actions_impl(item: &ItemImpl, listeners: &[Listener]) -> syn::Result<proc_macro2::TokenStream> {
    let mut arms = Vec::new();
    let mut mount = quote!(::std::result::Result::Ok(()));
    for impl_item in &item.items {
        let ImplItem::Fn(method) = impl_item else { continue };
        let ident = &method.sig.ident;
        let awaits = method.sig.asyncness.is_some();
        if ident == "mount" {
            if !awaits {
                return Err(syn::Error::new(method.sig.span(), "`mount` is `async`: it runs on the server, and may load data"));
            }
            mount = quote!(::unscripted_ui::ActionResult::__into(__this.mount().await));
            continue;
        }
        if ident == "updated" {
            let run = if awaits { quote!(__this.updated(&__field).await) } else { quote!(__this.updated(&__field)) };
            arms.push(quote! {
                "$updated" => {
                    let __field: ::std::string::String = ::unscripted_ui::__arg("updated", 0, __args.next().unwrap_or_default())?;
                    let mut __this = __this.borrow_mut();
                    ::unscripted_ui::ActionResult::__into(#run)
                }
            });
            continue;
        }
        if !is_action(method) {
            continue;
        }
        let name = ident.to_string();
        let mut reads = Vec::new();
        let mut passes = Vec::new();
        for (position, input) in method.sig.inputs.iter().skip(1).enumerate() {
            let FnArg::Typed(typed) = input else { continue };
            if !matches!(*typed.pat, Pat::Ident(_) | Pat::Wild(_)) {
                return Err(syn::Error::new(typed.pat.span(), "action arguments need plain names"));
            }
            let ty = &typed.ty;
            let local = format_ident!("__arg{position}");
            reads.push(quote! {
                let #local: #ty = ::unscripted_ui::__arg(&__method, #position, __args.next().unwrap_or_default())?;
            });
            passes.push(quote!(#local));
        }
        let run = if awaits { quote!(__this.#ident(#(#passes),*).await) } else { quote!(__this.#ident(#(#passes),*)) };
        arms.push(quote! {
            #name => {
                #(#reads)*
                let mut __this = __this.borrow_mut();
                ::unscripted_ui::ActionResult::__into(#run)
            }
        });
    }

    let listeners = listeners.iter().map(|Listener { kind, topic, method }| {
        quote!(::unscripted_ui::Listener { kind: #kind, topic: #topic, method: #method })
    });
    let self_ty = &item.self_ty;
    let (impl_generics, _, where_clause) = item.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics ::unscripted_ui::Actions for #self_ty #where_clause {
            const LISTENERS: &'static [::unscripted_ui::Listener] = &[#(#listeners),*];

            // An action holds its component while it waits: that's what keeps a second action
            // from starting on it, and why what comes meanwhile is queued.
            #[allow(clippy::await_holding_refcell_ref)]
            fn __dispatch(
                __this: ::std::rc::Rc<::std::cell::RefCell<Self>>,
                __method: ::std::string::String,
                __args: ::std::vec::Vec<::unscripted_ui::__private::Json>,
            ) -> ::unscripted_ui::__private::LocalFuture<::std::result::Result<(), ::unscripted_ui::ServerError>> {
                ::std::boxed::Box::pin(async move {
                    #[allow(unused_mut, unused_variables)]
                    let mut __args = __args.into_iter();
                    match __method.as_str() {
                        #(#arms)*
                        _ => ::std::result::Result::Err(::unscripted_ui::ServerError::no_action(&__method)),
                    }
                })
            }

            #[cfg(not(target_arch = "wasm32"))]
            fn __mount(
                &mut self,
            ) -> ::std::pin::Pin<::std::boxed::Box<dyn ::std::future::Future<Output = ::std::result::Result<(), ::unscripted_ui::ServerError>> + ::std::marker::Send + '_>> {
                let __this = self;
                ::std::boxed::Box::pin(async move { #mount })
            }
        }
    })
}

/// `#[server]` on an `async fn`: it runs on the server, and the browser calls it.
///
/// On the server, the function is as written, and registered so the page can call it by name.
/// In the browser build, its body is replaced by a call to the server (over the socket, or a
/// `POST`), with the same signature. So its arguments and its `Ok` value must be serde types both
/// builds have, and it returns `Result<T, ServerError>`. Put server-only `use` lines inside its
/// body: the browser build never sees it.
#[proc_macro_attribute]
pub fn server(_args: TokenStream, input: TokenStream) -> TokenStream {
    let item = parse_macro_input!(input as ItemFn);
    match server_impl(&item) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn server_impl(item: &ItemFn) -> syn::Result<proc_macro2::TokenStream> {
    let sig = &item.sig;
    if sig.asyncness.is_none() {
        return Err(syn::Error::new(sig.span(), "a #[server] function is `async`: the browser waits for it"));
    }
    if matches!(sig.output, ReturnType::Default) {
        return Err(syn::Error::new(sig.span(), "a #[server] function returns `Result<T, ServerError>`"));
    }
    let ident = &sig.ident;
    let vis = &item.vis;
    let attrs = &item.attrs;
    let mut names = Vec::new();
    let mut types = Vec::new();
    for input in &sig.inputs {
        let FnArg::Typed(typed) = input else {
            return Err(syn::Error::new(input.span(), "a #[server] function isn't a method"));
        };
        let Pat::Ident(pat) = &*typed.pat else {
            return Err(syn::Error::new(typed.pat.span(), "#[server] arguments need plain names"));
        };
        names.push(pat.ident.clone());
        types.push(typed.ty.clone());
    }
    let positions = 0..names.len();
    let name = ident.to_string();

    Ok(quote! {
        #[cfg(not(target_arch = "wasm32"))]
        #(#attrs)*
        #item

        #[cfg(not(target_arch = "wasm32"))]
        ::unscripted_ui::__private::inventory::submit! {
            ::unscripted_ui::__private::ServerFn {
                name: concat!(module_path!(), "::", #name),
                call: |__args| ::std::boxed::Box::pin(async move {
                    #[allow(unused_mut, unused_variables)]
                    let mut __args = __args.into_iter();
                    #(let #names: #types = ::unscripted_ui::__arg(#name, #positions, __args.next().unwrap_or_default())?;)*
                    ::unscripted_ui::__private::answer(#ident(#(#names),*).await)
                }),
            }
        }

        #[cfg(target_arch = "wasm32")]
        #(#attrs)*
        #vis #sig {
            ::unscripted_ui::__private::call(
                concat!(module_path!(), "::", #name),
                ::std::vec![#(::unscripted_ui::__private::to_json(&#names)),*],
            )
            .await
        }
    })
}

#[cfg(test)]
mod tests {
    use super::snake;

    #[test]
    fn struct_names_become_snake_case() {
        for (name, expected) in [
            ("Counter", "counter"),
            ("TodoList", "todo_list"),
            ("HTMLPreview", "html_preview"),
            ("ImageEditor", "image_editor"),
            ("DataLab", "data_lab"),
            ("Outpost2D", "outpost2d"),
            ("Vec3Field", "vec3_field"),
            ("HTTPServer2", "http_server2"),
            ("Ui", "ui"),
            ("A", "a"),
        ] {
            assert_eq!(snake(name), expected, "{name}");
        }
    }
}
