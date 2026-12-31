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

pub(crate) fn failure_or_null() -> Schema {
    let values = ObjectBuilder::new()
        .schema_type(Type::Object)
        .additional_properties(Some(ObjectBuilder::new().schema_type(Type::String)));
    let failure = ObjectBuilder::new()
        .schema_type(Type::Object)
        .property("code", ObjectBuilder::new().schema_type(Type::String))
        .required("code")
        .property("values", values)
        .required("values");
    OneOfBuilder::new()
        .item(failure)
        .item(ObjectBuilder::new().schema_type(Type::Null))
        .build()
        .into()
}
