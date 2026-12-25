use super::{Error, Files, MAX_MANIFEST, Release, Verified, key_pair, text};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::signature::{ED25519, KeyPair, UnparsedPublicKey};
use roxmltree::{Document, Node, ParsingOptions};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Protected {
    alg: String,
    jwk: Jwk,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Jwk {
    kty: String,
    crv: String,
    x: String,
}

#[derive(Serialize, Deserialize)]
struct Payload {
    schema: u32,
    role: String,
    // 新增展示字段不改变签名规则；保留原始 token，不能重序列化后验签。
    #[serde(flatten)]
    release: Release,
}

fn sign(payload: &Payload, seed: &[u8; 32]) -> Result<String, Error> {
    let pair = key_pair(seed);
    let header = Protected {
        alg: "EdDSA".into(),
        jwk: Jwk {
            kty: "OKP".into(),
            crv: "Ed25519".into(),
            x: B64.encode(pair.public_key()),
        },
    };
    let input = format!(
        "{}.{}",
        B64.encode(serde_json::to_vec(&header)?),
        B64.encode(serde_json::to_vec(payload)?)
    );
    let signature = pair.sign(input.as_bytes());
    Ok(format!("{input}.{}", B64.encode(signature)))
}

/// 从本机安装记录恢复签名清单；传入 `Verified::token` 原文。
pub fn verify_token(token: &str) -> Result<Verified, Error> {
    if token.len() as u64 > MAX_MANIFEST {
        return Err(Error::Invalid("插件 JWS 过大"));
    }
    let invalid = || Error::Invalid("插件 JWS 格式无效");
    let decode = |part: &str| B64.decode(part).map_err(|_| invalid());
    let (input, signature) = token.rsplit_once('.').ok_or_else(invalid)?;
    let (header, payload) = input.split_once('.').ok_or_else(invalid)?;
    let Protected { alg, jwk } = serde_json::from_slice(&decode(header)?)?;
    if alg != "EdDSA" || jwk.kty != "OKP" || jwk.crv != "Ed25519" {
        return Err(Error::Invalid("插件签名须使用 EdDSA / Ed25519"));
    }
    UnparsedPublicKey::new(&ED25519, decode(&jwk.x)?)
        .verify(input.as_bytes(), &decode(signature)?)
        .map_err(|_| Error::Invalid("插件签名无效"))?;
    let payload: Payload = serde_json::from_slice(&decode(payload)?)?;
    if payload.schema != 1 || payload.role != "plugin" {
        return Err(Error::Invalid("不支持的插件清单 schema 或 role"));
    }
    payload.release.validate()?;
    Ok(Verified {
        release: payload.release,
        key: jwk.x,
        token: token.to_owned(),
    })
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Result<Node<'a, 'input>, Error> {
    let mut matches = node.children().filter(|n| n.has_tag_name(name));
    let Some(found) = matches.next() else {
        return Err(Error::Invalid(".nuspec 缺少必填字段"));
    };
    if matches.next().is_some() || found.tag_name().namespace() != node.tag_name().namespace() {
        return Err(Error::Invalid(".nuspec 字段重复或命名空间不符"));
    }
    Ok(found)
}

/// 验证 NuGet 包身份；展示及安装字段只从验签通过的正文读取。
pub fn verify_manifest(xml: &[u8]) -> Result<Verified, Error> {
    if xml.len() as u64 > MAX_MANIFEST {
        return Err(Error::Invalid(".nuspec 过大"));
    }
    let doc = Document::parse_with_options(
        text(xml)?,
        ParsingOptions {
            nodes_limit: 2048,
            ..Default::default()
        },
    )?;
    let root = doc.root_element();
    if !root.has_tag_name("package") {
        return Err(Error::Invalid(".nuspec 根元素不是 package"));
    }
    // 全文只允许一条签名指令，且必须位于根元素之前，不能藏在 metadata 或注释中。
    let mut signatures = doc
        .descendants()
        .filter(|node| node.pi().is_some_and(|pi| pi.target == "island-release"));
    let token = signatures
        .next()
        .filter(|node| node.range().start < root.range().start)
        .and_then(|node| node.pi()?.value)
        .ok_or(Error::Invalid(".nuspec 缺少 island-release 签名"))?;
    if signatures.next().is_some() {
        return Err(Error::Invalid(".nuspec 包含多条 island-release 签名"));
    }
    let metadata = child(root, "metadata")?;
    let types = child(metadata, "packageTypes")?;
    if types.children().filter(Node::is_element).count() != 1
        || child(types, "packageType")?.attribute("name") != Some("IslandPlugin")
    {
        return Err(Error::Invalid("包类型须为 IslandPlugin"));
    }
    let verified = verify_token(token)?;
    for (tag, value) in [
        ("id", &verified.release.id),
        ("version", &verified.release.version),
    ] {
        let field = child(metadata, tag)?;
        if field.children().count() != 1 || field.text() != Some(value.as_str()) {
            return Err(Error::Invalid(".nuspec ID 或版本与签名清单不符"));
        }
    }
    Ok(verified)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="psmdcp" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>
  <Default Extension="nuspec" ContentType="application/octet-stream"/>
  <Default Extension="zip" ContentType="application/zip"/>
  <Default Extension="png" ContentType="image/png"/>
  <Default Extension="md" ContentType="text/markdown"/>
</Types>"#;

pub(super) fn add(files: &mut Files, release: Release, seed: &[u8; 32]) -> Result<(), Error> {
    let payload = Payload {
        schema: 1,
        role: "plugin".into(),
        release,
    };
    let token = sign(&payload, seed)?;
    let r = &payload.release;
    let id = &r.id;
    let version = &r.version;
    let name = escape(&r.name);
    let authors = escape(r.author.as_deref().unwrap_or("未署名"));
    let description = escape(r.description.as_deref().unwrap_or(&r.name));
    let mut tags = String::from("island");
    for tag in &r.tags {
        if !tag.eq_ignore_ascii_case("island") {
            tags.push(' ');
            tags.push_str(&escape(tag));
        }
    }
    let mut optional = String::new();
    if let Some(license) = &r.license {
        optional += &format!("<license type=\"expression\">{}</license>", escape(license));
    }
    if let Some(url) = &r.source {
        optional += &format!("<repository type=\"git\" url=\"{}\" />", escape(url));
    }
    if let Some(icon) = &r.store.icon {
        optional += &format!("<icon>{}</icon>", icon.path);
    }
    if let Some(readme) = &r.store.readme {
        optional += &format!("<readme>{}</readme>", readme.path);
    }
    if let Some(notes) = &r.store.release_notes {
        optional += &format!("<releaseNotes>{}</releaseNotes>", escape(notes));
    }
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<?island-release {token}?>
<package xmlns="http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd">
  <metadata>
    <id>{id}</id>
    <version>{version}</version>
    <title>{name}</title>
    <authors>{authors}</authors>
    <description>{description}</description>
    <tags>{tags}</tags>
    <packageTypes><packageType name="IslandPlugin" /></packageTypes>
    {optional}
  </metadata>
</package>"#
    );
    if xml.len() as u64 > MAX_MANIFEST {
        return Err(Error::Invalid(".nuspec 过大"));
    }
    Document::parse(&xml)?;
    files.insert(format!("{id}.nuspec"), xml.into_bytes());

    // NuGet 的 OPC 外壳使用稳定的关系 ID 和属性路径，不写构建时间或本机路径。
    let props = format!("package/services/metadata/core-properties/{id}.psmdcp");
    let rels = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Type="http://schemas.microsoft.com/packaging/2010/07/manifest" Target="/{id}.nuspec" Id="R1"/>
  <Relationship Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="/{props}" Id="R2"/>
</Relationships>"#
    );
    let core = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<coreProperties xmlns="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:creator>{authors}</dc:creator>
  <dc:description>{description}</dc:description>
  <dc:identifier>{id}</dc:identifier>
  <version>{version}</version>
  <dc:title>{name}</dc:title>
  <keywords>{tags}</keywords>
</coreProperties>"#
    );
    files.insert(
        "[Content_Types].xml".into(),
        CONTENT_TYPES.as_bytes().to_vec(),
    );
    files.insert("_rels/.rels".into(), rels.into_bytes());
    files.insert(props, core.into_bytes());
    Ok(())
}
