use sea_orm::entity::prelude::*;

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "item_steps")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub item_id: String,
    pub number: i32,
    pub position: i32,
    pub title: String,
    pub context: Option<String>,
    pub state: String,
    /// The note that became this step.
    pub origin_id: Option<String>,
    pub created_by: Option<String>,
    pub run_id: Option<String>,
    pub edited_by: Option<String>,
    pub edited_run_id: Option<String>,
    pub created_at: i64,
    pub version: i32,
}

impl ActiveModelBehavior for ActiveModel {}
