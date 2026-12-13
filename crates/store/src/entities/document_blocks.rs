use sea_orm::entity::prelude::*;

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "document_blocks")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub version_id: String,
    #[sea_orm(primary_key, auto_increment = false)]
    pub place: i32,
    pub kind: String,
    pub start_offset: i32,
    pub end_offset: i32,
    pub key: String,
}

impl ActiveModelBehavior for ActiveModel {}
