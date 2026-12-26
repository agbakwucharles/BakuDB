//! Roles and privileges. Changes are only described here and run after the user saw them.

use super::introspect::{num, opt, text, yes};
use crate::{
    adapter::Session,
    ddl::DdlPlan,
    error::{Error, Result},
    model::*,
    sql::{dialect::check_name, ident, literal, qualified},
};
use serde::{Deserialize, Serialize};

const E: Engine = Engine::Postgres;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Role {
    pub name: String,
    pub login: bool,
    pub superuser: bool,
    pub create_db: bool,
    pub create_role: bool,
    pub inherit: bool,
    pub replication: bool,
    pub bypass_rls: bool,
    pub connection_limit: i64,
    pub valid_until: Option<String>,
    pub member_of: Vec<String>,
    pub comment: Option<String>,
    /// Reserved by PostgreSQL
    pub system: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Privilege {
    /// `schema` or `table`
    pub kind: String,
    pub schema: String,
    pub object: String,
    pub privilege: String,
    pub grantable: bool,
    pub grantor: String,
}

pub async fn list(s: &mut dyn Session) -> Result<Vec<Role>> {
    let rows = s
        .fetch(
            "SELECT r.rolname::text, r.rolcanlogin::text, r.rolsuper::text, r.rolcreatedb::text, r.rolcreaterole::text, r.rolinherit::text, r.rolreplication::text,
                    r.rolbypassrls::text, r.rolconnlimit::text, r.rolvaliduntil::text,
                    (SELECT json_agg(g.rolname ORDER BY g.rolname)::text FROM pg_auth_members m JOIN pg_roles g ON g.oid = m.roleid WHERE m.member = r.oid),
                    shobj_description(r.oid, 'pg_authid'), (r.rolname LIKE 'pg\\_%')::text
             FROM pg_roles r ORDER BY 13, 1",
            &[],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| Role {
            name: text(r, 0),
            login: yes(r, 1),
            superuser: yes(r, 2),
            create_db: yes(r, 3),
            create_role: yes(r, 4),
            inherit: yes(r, 5),
            replication: yes(r, 6),
            bypass_rls: yes(r, 7),
            connection_limit: num(r, 8).unwrap_or(-1),
            valid_until: opt(r, 9),
            member_of: opt(r, 10).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default(),
            comment: opt(r, 11),
            system: yes(r, 12),
        })
        .collect())
}

/// Privileges granted to the role itself. Those it has through membership, ownership or PUBLIC are not listed.
pub async fn privileges(s: &mut dyn Session, role: &str) -> Result<Vec<Privilege>> {
    let rows = s
        .fetch(
            "SELECT 'table', n.nspname::text, c.relname::text, a.privilege_type, a.is_grantable::text, pg_get_userbyid(a.grantor)::text
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace, aclexplode(c.relacl) a
             WHERE c.relkind IN ('r','v','m','p','f') AND a.grantee = (SELECT oid FROM pg_roles WHERE rolname = $1)
             UNION ALL
             SELECT 'schema', n.nspname::text, '', a.privilege_type, a.is_grantable::text, pg_get_userbyid(a.grantor)::text
             FROM pg_namespace n, aclexplode(n.nspacl) a WHERE a.grantee = (SELECT oid FROM pg_roles WHERE rolname = $1)
             ORDER BY 2, 1, 3, 4",
            &[role.into()],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| Privilege {
            kind: text(r, 0),
            schema: text(r, 1),
            object: text(r, 2),
            privilege: text(r, 3),
            grantable: yes(r, 4),
            grantor: text(r, 5),
        })
        .collect())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Attributes {
    pub login: Option<bool>,
    pub superuser: Option<bool>,
    pub create_db: Option<bool>,
    pub create_role: Option<bool>,
    pub inherit: Option<bool>,
    pub replication: Option<bool>,
    pub connection_limit: Option<i64>,
    /// Empty removes the limit.
    pub valid_until: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "op")]
pub enum RoleChange {
    Create {
        name: String,
        attributes: Attributes,
    },
    Alter {
        name: String,
        attributes: Attributes,
    },
    Drop {
        name: String,
    },
    Join {
        role: String,
        member: String,
    },
    Leave {
        role: String,
        member: String,
    },
    /// With an empty `object`, the privilege is for the schema itself. `*` means all of its tables.
    Grant {
        role: String,
        schema: String,
        object: String,
        privileges: Vec<String>,
        grantable: bool,
    },
    Revoke {
        role: String,
        schema: String,
        object: String,
        privileges: Vec<String>,
    },
}

fn attributes(a: &Attributes, p: &mut DdlPlan) -> Result<String> {
    let mut out = String::new();
    for (v, name) in [
        (a.login, "LOGIN"),
        (a.superuser, "SUPERUSER"),
        (a.create_db, "CREATEDB"),
        (a.create_role, "CREATEROLE"),
        (a.inherit, "INHERIT"),
        (a.replication, "REPLICATION"),
    ] {
        match v {
            Some(true) => out.push_str(&format!(" {name}")),
            Some(false) => out.push_str(&format!(" NO{name}")),
            None => {}
        }
    }
    if a.superuser == Some(true) {
        p.warnings.push("A superuser skips every permission check.".into());
    }
    if let Some(n) = a.connection_limit {
        out.push_str(&format!(" CONNECTION LIMIT {n}"));
    }
    if let Some(d) = &a.valid_until {
        out.push_str(&format!(" VALID UNTIL {}", literal(E, if d.is_empty() { "infinity" } else { d })));
    }
    Ok(out)
}

fn target(schema: &str, object: &str, privileges: &[String]) -> Result<(String, String)> {
    let allowed: &[&str] = if object.is_empty() {
        &["USAGE", "CREATE"]
    } else {
        &["SELECT", "INSERT", "UPDATE", "DELETE", "TRUNCATE", "REFERENCES", "TRIGGER", "MAINTAIN"]
    };
    if privileges.is_empty() {
        return Err(Error::invalid("Choose at least one privilege."));
    }
    if let Some(bad) = privileges.iter().find(|p| !allowed.contains(&p.as_str())) {
        return Err(Error::invalid(format!("“{bad}” is not a privilege for this object.")));
    }
    let on = match object {
        "" => format!("SCHEMA {}", ident(E, schema)),
        "*" => format!("ALL TABLES IN SCHEMA {}", ident(E, schema)),
        t => format!("TABLE {}", qualified(E, schema, t)),
    };
    Ok((privileges.join(", "), on))
}

pub fn plan(c: &RoleChange) -> Result<DdlPlan> {
    let mut p = DdlPlan { transactional: true, ..Default::default() };
    let sql = match c {
        RoleChange::Create { name, attributes: a } => {
            check_name(name)?;
            p.warnings.push("The password is set separately, so it does not appear here.".into());
            format!("CREATE ROLE {}{}", ident(E, name), attributes(a, &mut p)?)
        }
        RoleChange::Alter { name, attributes: a } => {
            let a = attributes(a, &mut p)?;
            if a.is_empty() {
                return Err(Error::invalid("Nothing was changed."));
            }
            format!("ALTER ROLE {}{a}", ident(E, name))
        }
        RoleChange::Drop { name } => {
            p.destructive = true;
            p.warnings.push("This fails while the role owns objects or has privileges in any database of the server.".into());
            format!("DROP ROLE {}", ident(E, name))
        }
        RoleChange::Join { role, member } => format!("GRANT {} TO {}", ident(E, role), ident(E, member)),
        RoleChange::Leave { role, member } => format!("REVOKE {} FROM {}", ident(E, role), ident(E, member)),
        RoleChange::Grant { role, schema, object, privileges, grantable } => {
            let (what, on) = target(schema, object, privileges)?;
            if object == "*" {
                p.warnings.push("Tables created later are not included.".into());
            }
            format!("GRANT {what} ON {on} TO {}{}", ident(E, role), if *grantable { " WITH GRANT OPTION" } else { "" })
        }
        RoleChange::Revoke { role, schema, object, privileges } => {
            let (what, on) = target(schema, object, privileges)?;
            p.warnings.push("The role may still have access through a group, ownership or PUBLIC.".into());
            format!("REVOKE {what} ON {on} FROM {}", ident(E, role))
        }
    };
    p.statements.push(sql);
    Ok(p)
}

/// The password is hashed here, so the server log never contains it.
pub async fn set_password(s: &mut dyn Session, role: &str, password: &str) -> Result<()> {
    if password.is_empty() {
        return Err(Error::invalid("Enter a password."));
    }
    let hash = postgres_protocol::password::scram_sha_256(password.as_bytes());
    s.exec(&format!("ALTER ROLE {} PASSWORD {}", ident(E, role), literal(E, &hash)), &[]).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_are_quoted_and_checked() {
        let g = |object: &str, p: &str| RoleChange::Grant {
            role: "a\"b".into(),
            schema: "s".into(),
            object: object.into(),
            privileges: vec![p.into()],
            grantable: false,
        };
        assert_eq!(plan(&g("t", "SELECT")).unwrap().statements, ["GRANT SELECT ON TABLE \"s\".\"t\" TO \"a\"\"b\""]);
        assert_eq!(plan(&g("", "USAGE")).unwrap().statements, ["GRANT USAGE ON SCHEMA \"s\" TO \"a\"\"b\""]);
        assert!(plan(&g("t", "SELECT ON x TO y; --")).is_err());
        assert!(plan(&g("", "SELECT")).is_err());
        let a = Attributes { login: Some(true), create_db: Some(false), ..Default::default() };
        assert_eq!(
            plan(&RoleChange::Create { name: "u".into(), attributes: a }).unwrap().statements,
            ["CREATE ROLE \"u\" LOGIN NOCREATEDB"]
        );
    }
}
