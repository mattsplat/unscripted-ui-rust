//! The macros behind `unscripted-ui`. Use them through that crate.
//!
//! The same source is compiled twice: for the browser (`target_arch = "wasm32"`) and for the
//! server. These macros write what each side needs, under `#[cfg]`s.

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::spanned::Spanned;
use syn::{
    Data, DeriveInput, Fields, FnArg, ImplItem, ItemFn, ItemImpl, LitStr, Pat, ReturnType, Visibility,
    parse_macro_input,
};

/// `#[derive(Component)]` with `#[component(template = "templates/counter.html")]`: the
/// template, relative to the crate's `Cargo.toml`, compiled into both builds. The component's
/// name on the page is the struct's name in snake case, or `#[component(name = "...")]`.
#[proc_macro_derive(Component, attributes(component))]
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
    for attr in input.attrs.iter().filter(|attr| attr.path().is_ident("component")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("template") {
                template = Some(meta.value()?.parse()?);
            } else if meta.path.is_ident("name") {
                name = Some(meta.value()?.parse()?);
            } else {
                return Err(meta.error("expected `template = \"...\"` or `name = \"...\"`"));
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
    if !matches!(&input.data, Data::Struct(data) if matches!(data.fields, Fields::Named(_))) {
        return Err(syn::Error::new(input.ident.span(), "a component is a struct with named fields"));
    }
    let name = name.map(|name| name.value()).unwrap_or_else(|| snake(&input.ident.to_string()));
    let ident = &input.ident;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics ::unscripted_ui::Component for #ident #type_generics #where_clause {
            const NAME: &'static str = #name;
            const TEMPLATE: &'static str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", #template));
        }
    })
}

fn snake(name: &str) -> String {
    let mut out = String::new();
    for (index, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if index > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// `#[actions]` on a component's `impl` block: its `pub fn`s and `pub async fn`s are actions,
/// which the page calls by name (`u-on:click="increment"`), in the browser. Their arguments
/// come from the page as JSON.
///
/// `#[on("saved")]` calls an action when a component on the page dispatches `saved`, and
/// `#[on(push = "rooms.{room_id}")]` when the server publishes to that topic, with the payload
/// as the action's argument. `{field}` is filled from the component's state.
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

struct Listener {
    kind: &'static str,
    topic: LitStr,
    method: String,
}

fn is_action(method: &syn::ImplItemFn) -> bool {
    matches!(method.vis, Visibility::Public(_)) && matches!(method.sig.inputs.first(), Some(FnArg::Receiver(_)))
}

/// Removes the `#[on(...)]` attributes, since `on` isn't a real attribute, and returns them.
fn take_listeners(item: &mut ItemImpl) -> syn::Result<Vec<Listener>> {
    let mut listeners = Vec::new();
    for impl_item in &mut item.items {
        let ImplItem::Fn(method) = impl_item else { continue };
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
                listeners.push(Listener { kind: "event", topic: event, method: name });
                continue;
            }
            let mut topic = None;
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("push") {
                    topic = Some(meta.value()?.parse()?);
                    Ok(())
                } else {
                    Err(meta.error("expected `push = \"topic\"`, or an event's name: #[on(\"saved\")]"))
                }
            })?;
            let topic = topic.ok_or_else(|| syn::Error::new(attr.span(), "#[on] needs an event or `push = \"topic\"`"))?;
            listeners.push(Listener { kind: "push", topic, method: name });
        }
        method.attrs = kept;
    }
    Ok(listeners)
}

fn actions_impl(item: &ItemImpl, listeners: &[Listener]) -> syn::Result<proc_macro2::TokenStream> {
    let mut arms = Vec::new();
    for impl_item in &item.items {
        let ImplItem::Fn(method) = impl_item else { continue };
        if !is_action(method) {
            continue;
        }
        let ident = &method.sig.ident;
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
        let run = if method.sig.asyncness.is_some() {
            quote!(__this.#ident(#(#passes),*).await)
        } else {
            quote!(__this.#ident(#(#passes),*))
        };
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

            #[cfg(target_arch = "wasm32")]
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
        }
    })
}

/// `#[server]` on an `async fn`: it runs on the server, and the browser calls it.
///
/// On the server, the function is as written, and registered so the page can call it by name.
/// In the browser build, its body is replaced by a call over the page's socket (or a `POST`
/// when there's no socket), with the same signature. So its arguments and its `Ok` value must be
/// serde types both builds have, and it returns `Result<T, ServerError>`. Put server-only `use`
/// lines inside its body: the browser build never sees it.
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
