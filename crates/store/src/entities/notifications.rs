use sea_orm::entity::prelude::*;

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "notifications")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    pub user_id: String,
    pub kind: String,
    pub team_id: Option<String>,
    pub actor_id: Option<String>,
    pub created_at: i64,
    pub acknowledged_at: Option<i64>,
}

impl ActiveModelBehavior for ActiveModel {}
