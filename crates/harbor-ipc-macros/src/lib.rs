//! Derive macros for `harbor-ipc`'s compact binary `Encode` / `Decode` wire codec.

use std::collections::HashSet;

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::{Attribute, Data, DeriveInput, Fields, LitInt, Variant, parse_macro_input};

#[proc_macro_derive(Encode, attributes(ipc))]
pub fn derive_encode(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_encode(&input) {
        Ok(tokens) => tokens.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

#[proc_macro_derive(Decode, attributes(ipc))]
pub fn derive_decode(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_decode(&input) {
        Ok(tokens) => tokens.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn parse_tag_attr(attrs: &[Attribute]) -> syn::Result<Option<u8>> {
    let mut found = None;
    for attr in attrs {
        if !attr.path().is_ident("ipc") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("tag") {
                let value: LitInt = meta.value()?.parse()?;
                let tag: u8 = value.base10_parse()?;
                if found.replace(tag).is_some() {
                    return Err(meta.error("duplicate `#[ipc(tag = ...)]` attribute"));
                }
                Ok(())
            } else {
                Err(meta.error("unsupported `#[ipc(...)]` attribute"))
            }
        })?;
    }
    Ok(found)
}

fn assign_variant_tags<'a>(
    variants: impl IntoIterator<Item = &'a Variant>,
) -> syn::Result<Vec<(&'a Variant, u8)>> {
    let mut seen = HashSet::new();
    let mut next_tag: u16 = 0;
    let mut out = Vec::new();
    for variant in variants {
        let tag = match parse_tag_attr(&variant.attrs)? {
            Some(explicit) => explicit,
            None => u8::try_from(next_tag).map_err(|_| {
                syn::Error::new_spanned(&variant.ident, "IPC enum variant tag exceeds u8::MAX")
            })?,
        };
        if !seen.insert(tag) {
            return Err(syn::Error::new_spanned(
                &variant.ident,
                format!("duplicate IPC enum variant tag {tag}"),
            ));
        }
        next_tag = u16::from(tag) + 1;
        out.push((variant, tag));
    }
    Ok(out)
}

fn expand_encode(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    let body = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => {
                let steps = fields.named.iter().map(|field| {
                    let fname = field.ident.as_ref().expect("named field");
                    quote! { crate::codec::Encode::encode(&self.#fname, out)?; }
                });
                quote! { #(#steps)* }
            }
            Fields::Unnamed(fields) => {
                let steps = (0..fields.unnamed.len()).map(|idx| {
                    let index = syn::Index::from(idx);
                    quote! { crate::codec::Encode::encode(&self.#index, out)?; }
                });
                quote! { #(#steps)* }
            }
            Fields::Unit => quote! {},
        },
        Data::Enum(data) => {
            let tagged = assign_variant_tags(data.variants.iter())?;
            let arms = tagged.into_iter().map(|(variant, tag)| {
                let vident = &variant.ident;
                match &variant.fields {
                    Fields::Named(fields) => {
                        let names: Vec<_> = fields
                            .named
                            .iter()
                            .map(|f| f.ident.as_ref().expect("named field"))
                            .collect();
                        quote! {
                            Self::#vident { #(#names),* } => {
                                out.push(#tag);
                                #(crate::codec::Encode::encode(#names, out)?;)*
                            }
                        }
                    }
                    Fields::Unnamed(fields) => {
                        let bindings: Vec<_> = (0..fields.unnamed.len())
                            .map(|i| format_ident!("v{i}", span = Span::call_site()))
                            .collect();
                        quote! {
                            Self::#vident(#(#bindings),*) => {
                                out.push(#tag);
                                #(crate::codec::Encode::encode(#bindings, out)?;)*
                            }
                        }
                    }
                    Fields::Unit => quote! {
                        Self::#vident => out.push(#tag),
                    },
                }
            });
            quote! {
                match self {
                    #(#arms)*
                }
            }
        }
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                ident,
                "Encode cannot be derived for unions",
            ));
        }
    };

    Ok(quote! {
        impl #impl_generics crate::codec::Encode for #ident #ty_generics #where_clause {
            fn encode(&self, out: &mut ::std::vec::Vec<u8>) -> ::core::result::Result<(), crate::IpcError> {
                #body
                ::core::result::Result::Ok(())
            }
        }
    })
}

fn expand_decode(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let ident = &input.ident;
    let name_str = ident.to_string();
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    let body = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => {
                let inits = fields.named.iter().map(|field| {
                    let fname = field.ident.as_ref().expect("named field");
                    let fty = &field.ty;
                    quote! { #fname: <#fty as crate::codec::Decode>::decode(input)?, }
                });
                quote! {
                    ::core::result::Result::Ok(Self { #(#inits)* })
                }
            }
            Fields::Unnamed(fields) => {
                let inits = fields.unnamed.iter().map(|field| {
                    let fty = &field.ty;
                    quote! { <#fty as crate::codec::Decode>::decode(input)?, }
                });
                quote! {
                    ::core::result::Result::Ok(Self(#(#inits)*))
                }
            }
            Fields::Unit => quote! { ::core::result::Result::Ok(Self) },
        },
        Data::Enum(data) => {
            let tagged = assign_variant_tags(data.variants.iter())?;
            let arms = tagged.into_iter().map(|(variant, tag)| {
                let vident = &variant.ident;
                match &variant.fields {
                    Fields::Named(fields) => {
                        let inits = fields.named.iter().map(|f| {
                            let fname = f.ident.as_ref().expect("named field");
                            let fty = &f.ty;
                            quote! { #fname: <#fty as crate::codec::Decode>::decode(input)?, }
                        });
                        quote! {
                            #tag => ::core::result::Result::Ok(Self::#vident { #(#inits)* }),
                        }
                    }
                    Fields::Unnamed(fields) => {
                        let inits = fields.unnamed.iter().map(|f| {
                            let fty = &f.ty;
                            quote! { <#fty as crate::codec::Decode>::decode(input)?, }
                        });
                        quote! {
                            #tag => ::core::result::Result::Ok(Self::#vident(#(#inits)*)),
                        }
                    }
                    Fields::Unit => quote! {
                        #tag => ::core::result::Result::Ok(Self::#vident),
                    },
                }
            });
            quote! {
                match <u8 as crate::codec::Decode>::decode(input)? {
                    #(#arms)*
                    other => ::core::result::Result::Err(crate::IpcError::Codec(
                        ::std::format!(concat!("invalid ", #name_str, " {}"), other)
                    )),
                }
            }
        }
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                ident,
                "Decode cannot be derived for unions",
            ));
        }
    };

    Ok(quote! {
        impl #impl_generics crate::codec::Decode for #ident #ty_generics #where_clause {
            fn decode(input: &mut crate::codec::Cursor<'_>) -> ::core::result::Result<Self, crate::IpcError> {
                #body
            }
        }
    })
}
