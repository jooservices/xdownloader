//! The file of the API says `oneOf` a type and null, so the code says it the same way.
use utoipa::openapi::schema::{ObjectBuilder, OneOfBuilder, Schema, Type};

fn or_null(kind: Type) -> Schema {
    OneOfBuilder::new()
        .item(ObjectBuilder::new().schema_type(kind))
        .item(ObjectBuilder::new().schema_type(Type::Null))
        .build()
        .into()
}

pub(crate) fn flag() -> Schema {
    or_null(Type::Boolean)
}

pub(crate) fn number() -> Schema {
    or_null(Type::Integer)
}

pub(crate) fn text() -> Schema {
    or_null(Type::String)
}
