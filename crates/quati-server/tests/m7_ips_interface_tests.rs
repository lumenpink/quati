//! #22 — Endereços de acesso ao levantar.
//!
//! A formatação das URLs por interface é uma função pura sobre a lista
//! de IPs: loopback e endereços não-especificados ficam fora, duplicados
//! são removidos, e sem interface externa a saída é um aviso claro de
//! acesso apenas local.

use quati_server::rede::{linhas_de_anuncio, urls_das_interfaces};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(a, b, c, d))
}

#[test]
fn test_urls_uma_por_interface_nao_loopback() {
    let ips = vec![v4(192, 168, 0, 10), v4(10, 0, 0, 5)];
    let urls = urls_das_interfaces(&ips, 3000);
    assert_eq!(
        urls,
        vec![
            "http://10.0.0.5:3000".to_string(),
            "http://192.168.0.10:3000".to_string(),
        ]
    );
}

#[test]
fn test_urls_ignoram_loopback_nao_especificado_e_duplicados() {
    let ips = vec![
        v4(127, 0, 0, 1),
        v4(0, 0, 0, 0),
        v4(192, 168, 0, 10),
        v4(192, 168, 0, 10),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ];
    let urls = urls_das_interfaces(&ips, 8080);
    assert_eq!(urls, vec!["http://192.168.0.10:8080".to_string()]);
}

#[test]
fn test_urls_ipv6_com_colchetes() {
    let ips = vec![IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1))];
    let urls = urls_das_interfaces(&ips, 3000);
    assert_eq!(urls, vec!["http://[fe80::1]:3000".to_string()]);
}

#[test]
fn test_linhas_de_anuncio_com_interfaces_externas() {
    let linhas = linhas_de_anuncio(&[v4(192, 168, 0, 10)], 3000);
    assert_eq!(linhas, vec!["  alunos: http://192.168.0.10:3000"]);
}

#[test]
fn test_linhas_de_anuncio_so_loopback_avisa_acesso_local() {
    let linhas = linhas_de_anuncio(&[v4(127, 0, 0, 1)], 3000);
    assert_eq!(linhas.len(), 1);
    assert!(
        linhas[0].contains("127.0.0.1:3000"),
        "aviso deve dar o endereco local: {}",
        linhas[0]
    );
    assert!(
        linhas[0].to_lowercase().contains("local"),
        "aviso deve dizer que o acesso e so local: {}",
        linhas[0]
    );

    let linhas_vazio = linhas_de_anuncio(&[], 3000);
    assert_eq!(linhas_vazio, linhas);
}
