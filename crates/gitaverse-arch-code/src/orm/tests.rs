use gitaverse_arch_model::{Confidence, Ecosystem, Evidence, FileRole, SourceFile};

use super::*;
use crate::source::prepare;

fn package(root: &str) -> PackageFact {
    let ev = Evidence {
        path: Arc::from("manifest"),
        lines: None,
        matched: Arc::from("p"),
        detector: Arc::from("test.package"),
        confidence: Confidence::Exact,
    };
    PackageFact {
        ecosystem: Ecosystem::Other,
        name: Arc::from("p"),
        root: Arc::from(root),
        manifest: Arc::from("manifest"),
        workspace_root: false,
        deps: Vec::new(),
        technology: Vec::new(),
        evidence: ev,
    }
}

/// What the readers find in `files` (path, text) with packages at `roots`.
fn found(files: &[(&str, &str)], roots: &[&str]) -> Found {
    let files: Vec<SourceFile> = files
        .iter()
        .map(|(p, t)| SourceFile {
            path: Arc::from(*p),
            role: FileRole::Source,
            text: Arc::from(*t),
        })
        .collect();
    let packages: Vec<PackageFact> = roots.iter().map(|r| package(r)).collect();
    detect(&prepare(&files), &packages)
}

/// `name: field -> target.field` for every field of `entities` that refers to something, and
/// `name: field` with its keys for the others.
fn fields(entities: &[EntityFact]) -> Vec<String> {
    let mut out = Vec::new();
    for e in entities {
        for f in &e.fields {
            let keys: String = [(f.primary, 'P'), (f.unique, 'U'), (f.nullable, 'N')]
                .iter()
                .filter(|(on, _)| *on)
                .map(|(_, c)| *c)
                .collect();
            let refers = f
                .references
                .as_ref()
                .map(|(t, c)| format!(" -> {t}.{c}"))
                .unwrap_or_default();
            let head = format!("{}: {} {keys}", e.name, f.name);
            out.push(format!("{}{refers}", head.trim_end()));
        }
    }
    out
}

#[test]
fn the_schema_root_is_the_nearest_package_root() {
    let roots = ["", "backend", "backend/api", "front"];
    assert_eq!(
        schema_root("backend/api/orders/models.py", &roots).as_ref(),
        "backend/api"
    );
    assert_eq!(
        schema_root("backend/api/models.py", &roots).as_ref(),
        "backend/api"
    );
    assert_eq!(
        schema_root("backend/apix/models.py", &roots).as_ref(),
        "backend"
    );
    assert_eq!(schema_root("tools/x.py", &roots).as_ref(), "");
    assert_eq!(schema_root("tools/x.py", &["backend"]).as_ref(), "");
    assert_eq!(schema_root("models.py", &[]).as_ref(), "");
}

#[test]
fn helpers_split_arguments_and_names() {
    assert_eq!(snake_case("CustomerId"), "customer_id");
    assert_eq!(snake_case("Id"), "id");
    assert_eq!(snake_case("already_snake"), "already_snake");
    let text = "Customer, on_delete=models.CASCADE, to_field=\"code\", choices=[(1, 'a')]";
    let code = "Customer, on_delete=models.CASCADE, to_field=\"    \", choices=[(1, ' ')]";
    let args: Vec<&str> = split_args(code, text, 0, text.len())
        .into_iter()
        .map(|(_, _, t)| t)
        .collect();
    assert_eq!(
        args,
        [
            "Customer",
            "on_delete=models.CASCADE",
            "to_field=\"code\"",
            "choices=[(1, 'a')]"
        ]
    );
    assert_eq!(kwarg("to_field=\"code\""), Some(("to_field", "\"code\"")));
    assert_eq!(kwarg("a == b"), None);
    assert_eq!(unquote("'x'"), Some("x"));
    assert_eq!(unquote("r\"^a$\""), Some("^a$"));
    assert_eq!(unquote("x"), None);
}

#[test]
fn python_classes_have_a_body_and_its_statements() {
    let code = "class A(Base):\n    x = 1\n\n    class Meta:\n        y = 2\n    z = 3\nw = 4\n";
    let classes = py_classes(code);
    let names: Vec<&str> = classes.iter().map(|c| c.name).collect();
    assert_eq!(names, ["A", "Meta"]);
    let a = classes.first().expect("A");
    let statements: Vec<&str> = py_statements(code, a).into_iter().map(|(_, l)| l).collect();
    assert_eq!(statements, ["x = 1", "class Meta:", "z = 3"]);
}

#[test]
fn references_name_the_targets_fact_and_prefer_the_same_directory() {
    let files = [
        (
            "a/models.py",
            "from django.db import models\n\nclass Item(models.Model):\n    code = models.CharField(primary_key=True)\n\n    class Meta:\n        db_table = \"items_a\"\n",
        ),
        (
            "b/models.py",
            "from django.db import models\n\nclass Item(models.Model):\n    pass\n\nclass Use(models.Model):\n    item = models.ForeignKey(Item, on_delete=models.CASCADE)\n    other = models.ForeignKey(\"Missing\", on_delete=models.CASCADE)\n",
        ),
    ];
    let f = found(&files, &[""]);
    let shown = fields(&f.django);
    assert!(
        shown.contains(&"Use: item_id -> Item.id".to_owned()),
        "{shown:?}"
    );
    assert!(
        shown.contains(&"Use: other_id -> Missing.id".to_owned()),
        "{shown:?}"
    );
    // In another package the same class name is another entity.
    let f = found(&files, &["a", "b"]);
    let ids: Vec<(String, String)> = f
        .django
        .iter()
        .map(|e| (e.schema_root.to_string(), e.name.to_string()))
        .collect();
    assert_eq!(
        ids,
        [
            ("a".to_owned(), "items_a".to_owned()),
            ("b".to_owned(), "Item".to_owned()),
            ("b".to_owned(), "Use".to_owned()),
        ]
    );
}

#[test]
fn django_models_inherit_abstract_fields_and_get_an_implicit_id() {
    let base = "from django.db import models\n\nclass Stamped(models.Model):\n    created = models.DateTimeField()\n\n    class Meta:\n        abstract = True\n";
    let models = "from django.db import models\nfrom core.models import Stamped\n\nclass Node(Stamped):\n    parent = models.ForeignKey(\"self\", null=True, on_delete=models.CASCADE)\n    peers = models.ManyToManyField(\"Node\")\n    twin = models.OneToOneField(\"Node\", db_column=\"twin_ref\", on_delete=models.CASCADE)\n";
    let not_django = "class Fake(models.Model):\n    x = models.CharField()\n";
    let f = found(
        &[
            ("core/models.py", base),
            ("app/models.py", models),
            ("other/models.py", not_django),
        ],
        &[""],
    );
    assert_eq!(
        fields(&f.django),
        [
            "Node: id P",
            "Node: created",
            "Node: parent_id N -> Node.id",
            "Node: peers N -> Node.id",
            "Node: twin_ref U -> Node.id",
        ]
    );
}

#[test]
fn sqlalchemy_columns_know_when_they_may_be_null() {
    let py = "from sqlalchemy import Column, ForeignKey, Integer\nfrom sqlalchemy.orm import Mapped, mapped_column, relationship\n\nclass A(Base):\n    __tablename__ = 'a'\n    id = Column(Integer, primary_key=True)\n    plain = Column(Integer)\n    strict = Column(Integer, nullable=False)\n    m: Mapped[int] = mapped_column()\n    o: Mapped[Optional[int]] = mapped_column()\n    forced: Mapped[int] = mapped_column(nullable=True)\n    b_id = Column(ForeignKey('b.key'))\n    b = relationship('B')\n\nclass NoTable(Base):\n    x = Column(Integer)\n";
    let f = found(&[("app/models.py", py)], &[]);
    assert_eq!(
        fields(&f.sqlalchemy),
        [
            "a: id P",
            "a: plain N",
            "a: strict",
            "a: m",
            "a: o N",
            "a: forced N",
            "a: b_id N -> b.key",
        ]
    );
    let not_sqlalchemy = py.replace("sqlalchemy", "other_orm");
    assert_eq!(
        found(&[("app/models.py", &not_sqlalchemy)], &[]).sqlalchemy,
        []
    );
}

#[test]
fn typeorm_relations_own_a_column_only_on_the_joining_side() {
    let ts = "@Entity()\nexport class A {\n  @PrimaryGeneratedColumn() id: number;\n  @Column() bId: number;\n  @ManyToOne(() => B) b: B;\n  @OneToOne(() => C) @JoinColumn() c: C;\n  @OneToOne(() => D) d: D;\n  @OneToMany(() => E, (e) => e.a) es: E[];\n  @ManyToMany(() => F) fs: F[];\n}\n// @Entity() class Hidden {}\n";
    let f = found(&[("src/a.ts", ts)], &[]);
    assert_eq!(
        fields(&f.typeorm),
        ["A: id P", "A: bId -> B.id", "A: cId UN -> C.id"]
    );
}

#[test]
fn diesel_joins_stay_within_their_package() {
    let schema = "diesel::table! {\n    public.posts (user_id, slug) {\n        user_id -> Int4,\n        slug -> Text,\n    }\n}\ntable! {\n    users {\n        id -> Int4,\n    }\n}\n";
    let joins = "joinable!(posts -> users (user_id));\n";
    let f = found(
        &[("a/src/schema.rs", schema), ("a/src/joins.rs", joins)],
        &["a"],
    );
    assert_eq!(
        fields(&f.diesel),
        [
            "posts: user_id P -> users.id",
            "posts: slug P",
            "users: id P"
        ]
    );
    let f = found(
        &[("a/src/schema.rs", schema), ("b/src/joins.rs", joins)],
        &["a", "b"],
    );
    assert!(fields(&f.diesel).iter().all(|f| !f.contains("->")));
    assert!(
        f.diesel
            .iter()
            .all(|e| e.evidence.confidence == Confidence::Exact)
    );
}

#[test]
fn sea_orm_relations_find_the_module_of_their_target() {
    let parent = "#[sea_orm(table_name = \"parents\")]\npub struct Model {\n    #[sea_orm(primary_key)]\n    pub code: String,\n}\n";
    let child = "#[sea_orm(table_name = \"children\")]\npub struct Model {\n    #[sea_orm(primary_key)]\n    pub id: i32,\n    pub parent_code: String,\n    pub up_id: Option<i32>,\n}\npub enum Relation {\n    #[sea_orm(belongs_to = \"super::parent::Entity\", from = \"Column::ParentCode\", to = \"super::parent::Column::Code\")]\n    Parent,\n    #[sea_orm(belongs_to = \"Entity\", from = \"Column::UpId\", to = \"Column::Id\")]\n    Up,\n}\n";
    let f = found(
        &[
            ("src/entities/parent/mod.rs", parent),
            ("src/entities/child.rs", child),
        ],
        &[""],
    );
    assert_eq!(
        fields(&f.sea_orm),
        [
            "children: id P",
            "children: parent_code -> parents.code",
            "children: up_id N -> children.id",
            "parents: code P",
        ]
    );
}

#[test]
fn every_reader_gives_nothing_for_other_languages() {
    let f = found(
        &[
            ("a.go", "table! { t (id) { id -> Int4, } }"),
            ("b.cs", "@Entity() class A {}"),
        ],
        &[""],
    );
    assert!(f.typeorm.is_empty() && f.diesel.is_empty() && f.sea_orm.is_empty());
    assert!(f.django.is_empty() && f.sqlalchemy.is_empty());
}
