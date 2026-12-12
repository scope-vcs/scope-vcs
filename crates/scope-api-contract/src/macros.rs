macro_rules! contract_types {
    () => {};
    (@struct [$($meta:tt)*] $name:ident {
        $($(#[$field_meta:meta])* pub $field:ident: $type:ty $(=> $convert:ident)?,)*
    }) => {
        #[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
        #[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
        $($meta)*
        pub struct $name {
            $($(#[$field_meta])* pub $field: $type,)*
        }
    };
    (@from $source:ty => $target:ty {
        $($(#[$field_meta:meta])* pub $field:ident: $type:ty $(=> $convert:ident)?,)*
    }) => {
        impl From<$source> for $target {
            fn from(value: $source) -> Self {
                Self {
                    $($field: contract_types!(@convert value.$field $(, $convert)?),)*
                }
            }
        }
    };
    (@convert $value:expr) => { $value };
    (@convert $value:expr, into) => { $value.into() };
    (@convert $value:expr, into_vec) => { $value.into_iter().map(Into::into).collect() };
    (@convert $value:expr, into_option) => { $value.map(Into::into) };
    (
        $(#[$meta:meta])*
        pub struct $name:ident: From<$domain:ty> + Into<$back:ty> $fields:tt
        $($rest:tt)*
    ) => {
        contract_types!($(#[$meta])* pub struct $name: From<$domain> $fields);
        contract_types!(@from $name => $back $fields);
        contract_types!($($rest)*);
    };
    ($(#[$meta:meta])* pub struct $name:ident: From<$domain:ty> $fields:tt $($rest:tt)*) => {
        contract_types!(@struct [$(#[$meta])*] $name $fields);
        contract_types!(@from $domain => $name $fields);
        contract_types!($($rest)*);
    };
    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            $($(#[$field_meta:meta])* pub $field:ident: $type:ty,)*
        }
        $($rest:tt)*
    ) => {
        contract_types!(@struct [$(#[$meta])*] $name {
            $($(#[$field_meta])* pub $field: $type,)*
        });
        contract_types!($($rest)*);
    };
    ($(#[$meta:meta])* pub enum $name:ident $variants:tt $($rest:tt)*) => {
        #[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
        #[cfg_attr(feature = "ts", derive(schemars::JsonSchema, ts_rs::TS))]
        $(#[$meta])*
        pub enum $name $variants
        contract_types!($($rest)*);
    };
}

macro_rules! wire_enum {
    ($(#[$meta:meta])* $wire:ident => $domain:ident { $($variant:ident),+ $(,)? }) => {
        contract_types! {
            #[derive(Copy, Eq, PartialEq)]
            $(#[$meta])*
            pub enum $wire {
                $($variant),+
            }
        }

        impl From<$domain> for $wire {
            fn from(value: $domain) -> Self {
                match value {
                    $($domain::$variant => Self::$variant),+
                }
            }
        }

        impl From<$wire> for $domain {
            fn from(value: $wire) -> Self {
                match value {
                    $($wire::$variant => Self::$variant),+
                }
            }
        }
    };
}
