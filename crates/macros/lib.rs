//! `#[message]`, `#[state]`, `#[step]`, `#[item]` and `parallel!`: the macros of trame's surface
//! (INTERFACE.md 3, 5.3, 5.4). Every
//! expansion names `::trame` and `::trame::__bytemuck`, so a user depends on trame alone. Only
//! the grammar accepted here is the surface; the driver checks what the expansions call.

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2, TokenTree};
use quote::{ToTokens, format_ident, quote};
use syn::meta::ParseNestedMeta;
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::{Attribute, Expr, FnArg, Ident, ItemFn, ItemStruct, Pat, PathArguments, Token, Type, parse_quote};

/// Marks a struct as a message type (INTERFACE.md 3, "Messages"). It adds `#[repr(C)]`, `Clone`, `Copy`,
/// and bytemuck's `Pod` and `Zeroable` derives, which check that the struct has no padding and that
/// every bit pattern is valid. The blanket impl of `trame::Message` for `Pod` types makes it a message.
///
/// Refused: generic structs, enums, any `repr` other than `C` (`packed` and `transparent` skip
/// bytemuck's padding check), and a user `derive` of `Clone` or `Copy`.
#[proc_macro_attribute]
pub fn message(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand_message(attr.into(), item).unwrap_or_else(|e| e.to_compile_error()).into()
}

fn expand_message(attr: TokenStream2, item: TokenStream) -> syn::Result<TokenStream2> {
    if !attr.is_empty() {
        return Err(syn::Error::new_spanned(attr, "#[trame::message] takes no arguments"));
    }
    let mut s: ItemStruct = syn::parse(item)?;
    if !s.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&s.generics, "a message type cannot be generic"));
    }
    for a in &s.attrs {
        check_attr(a)?;
    }
    for field in &s.fields {
        check_field_type(field.ty.to_token_stream())?;
    }
    // `check_attr` admits only `repr(C)`, so a repr the user wrote already says what is wanted.
    if !s.attrs.iter().any(|a| a.path().is_ident("repr")) {
        s.attrs.insert(0, parse_quote!(#[repr(C)]));
    }
    s.attrs.push(parse_quote!(#[derive(::core::clone::Clone, ::core::marker::Copy, ::trame::__bytemuck::Pod, ::trame::__bytemuck::Zeroable)]));
    s.attrs.push(parse_quote!(#[bytemuck(crate = "::trame::__bytemuck")]));
    let name = &s.ident;
    // A message is an object too: it crosses between leaders (INTERFACE.md 6).
    let object = object::derive_object(s.to_token_stream())?;
    // A message is its bytes (Pod), so it is plain too: a state may hold it.
    Ok(quote! {
        #s
        #object
        // SAFETY: a Pod type is its bytes (CONTRACT.md M2, M3).
        unsafe impl ::trame::Plain for #name {}
    })
}

/// A field type may not name a reference, a raw pointer or a function pointer (INTERFACE.md 3). The
/// check reads the tokens, so it sees through nesting (`[*const u8; 2]`) but not through a type
/// alias: an alias that hides a pointer is the implementer's promise to keep.
fn check_field_type(ts: TokenStream2) -> syn::Result<()> {
    let tts: Vec<TokenTree> = ts.into_iter().collect();
    for (i, tt) in tts.iter().enumerate() {
        match tt {
            TokenTree::Group(g) => check_field_type(g.stream())?,
            TokenTree::Punct(p) if p.as_char() == '&' => {
                return Err(syn::Error::new(p.span(), "a message field may not be a reference"));
            }
            // `*const T` and `*mut T` are raw pointers; `*` alone is multiplication, as in `[u8; 2 * 4]`.
            TokenTree::Punct(p)
                if p.as_char() == '*'
                    && matches!(tts.get(i + 1), Some(TokenTree::Ident(n)) if n == "const" || n == "mut") =>
            {
                return Err(syn::Error::new(p.span(), "a message field may not be a raw pointer"));
            }
            TokenTree::Ident(i) if i == "fn" => {
                return Err(syn::Error::new(i.span(), "a message field may not be a function pointer"));
            }
            _ => {}
        }
    }
    Ok(())
}

/// A user attribute on a message must not undo what the macro adds.
fn check_attr(a: &Attribute) -> syn::Result<()> {
    if a.path().is_ident("repr") {
        let mut ok = false;
        a.parse_nested_meta(|m: ParseNestedMeta| {
            ok = m.path.is_ident("C") && m.input.is_empty();
            if ok { Ok(()) } else { Err(m.error("a message type may only be `repr(C)`")) }
        })?;
        if !ok {
            return Err(syn::Error::new_spanned(a, "a message type may only be `repr(C)`"));
        }
    }
    if a.path().is_ident("derive") {
        a.parse_nested_meta(|m: ParseNestedMeta| {
            if m.path.is_ident("Clone") || m.path.is_ident("Copy") {
                Err(m.error("#[trame::message] derives Clone and Copy itself; remove this"))
            } else {
                Ok(())
            }
        })?;
    }
    Ok(())
}

/// Marks `fn f(x: &I, slot: &mut S, cx: &C)` as a `parallel!` item (INTERFACE.md 5.4). The function
/// itself is unchanged; the attribute adds the hidden kind `__trame_kind_f` that `parallel!` reads.
/// `key = <expr>` names the key, an expression over the first parameter, and generates the hidden key
/// function `__trame_key_f(x: &I) -> usize` whose body it is. `key = index` (the bare identifier) is
/// the positional form: item i folds into slot i, and no key function is made.
///
/// `#[trame::item(key = x.index as usize)]`, `#[trame::item(key = index)]`
#[proc_macro_attribute]
pub fn item(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand_item(attr.into(), item).unwrap_or_else(|e| e.to_compile_error()).into()
}

fn expand_item(attr: TokenStream2, item: TokenStream) -> syn::Result<TokenStream2> {
    let mut key: Option<Expr> = None;
    let parser = syn::meta::parser(|m: ParseNestedMeta| {
        if m.path.is_ident("key") {
            key = Some(m.value()?.parse()?);
            Ok(())
        } else {
            Err(m.error("#[trame::item] takes only `key = <expr>`"))
        }
    });
    parser.parse2(attr)?;
    let key = key.ok_or_else(|| syn::Error::new(Span::call_site(), "#[trame::item] needs `key = <expr>`"))?;

    let f: ItemFn = syn::parse(item)?;
    if !f.sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&f.sig.generics, "an item function cannot be generic yet"));
    }
    let inputs: Vec<&FnArg> = f.sig.inputs.iter().collect();
    let [FnArg::Typed(first), FnArg::Typed(second), FnArg::Typed(third)] = inputs.as_slice() else {
        return Err(syn::Error::new_spanned(&f.sig, "an item takes exactly (x: &I, slot: &mut S, cx: &C)"));
    };
    let Pat::Ident(first_name) = &*first.pat else {
        return Err(syn::Error::new_spanned(&first.pat, "the item's first parameter must be a plain name"));
    };
    let Type::Reference(first_ref) = &*first.ty else {
        return Err(syn::Error::new_spanned(&first.ty, "the item's first parameter is `&I`"));
    };
    if first_ref.mutability.is_some() {
        return Err(syn::Error::new_spanned(&first.ty, "the item's first parameter is `&I`"));
    }
    let elem = first_ref.elem.clone();
    if !matches!(&*second.ty, Type::Reference(r) if r.mutability.is_some()) {
        return Err(syn::Error::new_spanned(&second.ty, "the item's second parameter is `&mut S`"));
    }
    if !matches!(&*third.ty, Type::Reference(r) if r.mutability.is_none()) {
        return Err(syn::Error::new_spanned(&third.ty, "the item's third parameter is `&C`"));
    }
    let (name, ty, vis) = (&first_name.ident, &first.ty, &f.vis);
    let kind = kind_ident(&f.sig.ident);
    // The positional form: the key is the bare identifier `index`, kappa(i, x) = i (INTERFACE.md 5.4).
    let positional = match &key {
        Expr::Path(p) => {
            !p.path.leading_colon.is_some()
                && p.path.segments.len() == 1
                && p.path.segments[0].ident == "index"
                && matches!(p.path.segments[0].arguments, PathArguments::None)
        }
        _ => false,
    };
    if positional {
        return Ok(quote! {
            #f
            #[doc(hidden)]
            #[allow(non_camel_case_types)]
            #vis struct #kind;
            impl ::trame::__rt::Kind for #kind {
                type Input = #elem;
                fn fold<S, C, F>(&self, f: F, cx: &C, items: &[#elem], slots: &mut [S])
                where
                    F: Fn(&#elem, &mut S, &C),
                {
                    ::trame::__rt::parallel_positional(f, cx, items, slots)
                }
            }
        });
    }
    let key_fn = key_ident(&f.sig.ident);
    Ok(quote! {
        #f
        #[doc(hidden)]
        #vis fn #key_fn(#name: #ty) -> usize {
            #key
        }
        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        #vis struct #kind;
        impl ::trame::__rt::Kind for #kind {
            type Input = #elem;
            fn fold<S, C, F>(&self, f: F, cx: &C, items: &[#elem], slots: &mut [S])
            where
                F: Fn(&#elem, &mut S, &C),
            {
                ::trame::__rt::parallel(#key_fn, f, cx, items, slots)
            }
        }
    })
}

/// `parallel!(f, &cx, &items, &mut slots)`: apply the item `f` to `items` (INTERFACE.md 5.4). Answers `()`.
/// Aborts when some item's key is not below `slots.len()`, after the items before its own 256-item block
/// have run; a positional item (`key = index`) aborts before any item runs, when `items.len()` exceeds
/// `slots.len()`. Without `--cfg trame_checked` (set by `cargo trame`) it is a compile error.
#[proc_macro]
pub fn parallel(input: TokenStream) -> TokenStream {
    expand_parallel(input.into()).unwrap_or_else(|e| e.to_compile_error()).into()
}

fn expand_parallel(input: TokenStream2) -> syn::Result<TokenStream2> {
    let args = Punctuated::<Expr, Token![,]>::parse_terminated.parse2(input)?;
    if args.len() != 4 {
        return Err(syn::Error::new_spanned(&args, "parallel! takes (f, &cx, &items, &mut slots)"));
    }
    let mut args = args.into_iter();
    let (f, cx, items, slots) =
        (args.next().unwrap(), args.next().unwrap(), args.next().unwrap(), args.next().unwrap());
    let Expr::Path(fp) = &f else {
        return Err(syn::Error::new_spanned(&f, "parallel!: the first argument is the name of an item function"));
    };
    let mut kind_path = fp.clone();
    let last = kind_path.path.segments.last_mut().expect("a path has a segment");
    if !matches!(last.arguments, PathArguments::None) {
        return Err(syn::Error::new_spanned(&f, "parallel!: an item function cannot be generic"));
    }
    last.ident = kind_ident(&last.ident);
    Ok(quote! {
        {
            #[cfg(not(trame_checked))]
            compile_error!("this build needs a cfg: use `cargo trame` (the checker), or set RUSTFLAGS=\"--cfg trame_checked\" to build without it (INTERFACE.md, Checked builds; src/backends/README.md, Build and run)");
            #[cfg(trame_checked)]
            ::trame::__check::item(&#f);
            ::trame::__rt::dispatch(&#kind_path, #f, #cx, #items, #slots)
        }
    })
}

mod object;
mod state;

/// `#[derive(trame::Object)]` on a struct or enum: implements `trame::Object` (INTERFACE.md 6, Definition (Objects))
/// when every field's type is an object; a field that is not is a compile error at that field.
#[proc_macro_derive(Object)]
pub fn derive_object(item: TokenStream) -> TokenStream {
    object::derive_object(item.into()).unwrap_or_else(|e| e.to_compile_error()).into()
}

/// `#[derive(trame::Plain)]` on a struct or enum: implements `trame::Plain` (CONTRACT.md M2, M3)
/// when every field's type is plain; a field that is not is a compile error at that field.
#[proc_macro_derive(Plain)]
pub fn derive_plain(item: TokenStream) -> TokenStream {
    state::derive_plain(item.into()).unwrap_or_else(|e| e.to_compile_error()).into()
}

/// `#[trame::state(steps(a, b), stop = f, pool = P, error = E)]` on a struct with named fields: the
/// struct is a worker's state (INTERFACE.md 5.3). Without `--cfg trame_checked` it is a compile error.
#[proc_macro_attribute]
pub fn state(attr: TokenStream, item: TokenStream) -> TokenStream {
    state::expand_state(attr.into(), item.into()).unwrap_or_else(|e| e.to_compile_error()).into()
}

/// `#[trame::step(S, receives = A, B, weight = 0.5)]` on a function whose parameters are fields of
/// `S`, as `&T` or `&mut T`, or `pool: &P`.
#[proc_macro_attribute]
pub fn step(attr: TokenStream, item: TokenStream) -> TokenStream {
    state::expand_step(attr.into(), item.into()).unwrap_or_else(|e| e.to_compile_error()).into()
}

/// The hidden key function of item `f`.
fn key_ident(f: &Ident) -> Ident {
    format_ident!("__trame_key_{}", f)
}

/// The hidden kind marker of item `f`, on which `#[trame::item]` implements `trame::__rt::Kind`.
fn kind_ident(f: &Ident) -> Ident {
    format_ident!("__trame_kind_{}", f)
}
