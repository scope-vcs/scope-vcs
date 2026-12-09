use super::*;

pub(crate) mod object_reference {
    use super::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "scope_object_references")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub object_key: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub ref_kind: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub ref_id: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}
