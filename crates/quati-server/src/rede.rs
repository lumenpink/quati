//! Endereços de acesso ao levantar (#22).
//!
//! A formatação das URLs é pura (`urls_das_interfaces` /
//! `linhas_de_anuncio` sobre uma lista de IPs); a leitura do sistema
//! operacional fica isolada em `ips_das_interfaces`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Uma URL `http://<ip>:<porta>` por interface utilizável pela turma:
/// fora loopback e endereços não-especificados, sem duplicados, em
/// ordem estável. IPv6 vai entre colchetes.
pub fn urls_das_interfaces(ips: &[IpAddr], porta: u16) -> Vec<String> {
    let mut unicos: Vec<IpAddr> = Vec::new();
    for ip in ips {
        if ip.is_loopback() || ip.is_unspecified() {
            continue;
        }
        if !unicos.contains(ip) {
            unicos.push(*ip);
        }
    }
    unicos.sort();
    unicos
        .iter()
        .map(|ip| match ip {
            IpAddr::V6(v6) => format!("http://[{v6}]:{porta}"),
            IpAddr::V4(v4) => format!("http://{v4}:{porta}"),
        })
        .collect()
}

/// Linhas impressas no console ao levantar: uma `alunos: <url>` por
/// interface externa, ou um aviso claro de acesso apenas local quando
/// não há nenhuma.
pub fn linhas_de_anuncio(ips: &[IpAddr], porta: u16) -> Vec<String> {
    let urls = urls_das_interfaces(ips, porta);
    if urls.is_empty() {
        return vec![format!(
            "  aviso: nenhuma interface externa encontrada; acesso apenas local: http://127.0.0.1:{porta}"
        )];
    }
    urls.iter().map(|u| format!("  alunos: {u}")).collect()
}

/// Lê os endereços IP de todas as interfaces de rede (Unix:
/// `getifaddrs`). Em outras plataformas, devolve só o loopback e o
/// anúncio cai no aviso de acesso local.
pub fn ips_das_interfaces() -> Vec<IpAddr> {
    #[cfg(unix)]
    {
        listar_unix()
    }
    #[cfg(not(unix))]
    {
        vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]
    }
}

#[cfg(unix)]
fn listar_unix() -> Vec<IpAddr> {
    let mut ips = Vec::new();
    unsafe {
        let mut lista: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut lista) != 0 || lista.is_null() {
            return vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
        }
        let mut atual = lista;
        while !atual.is_null() {
            let ifa = &*atual;
            if !ifa.ifa_addr.is_null() {
                let familia = i32::from((*ifa.ifa_addr).sa_family);
                if familia == libc::AF_INET {
                    let addr = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    ips.push(IpAddr::V4(Ipv4Addr::from(u32::from_be(
                        addr.sin_addr.s_addr,
                    ))));
                } else if familia == libc::AF_INET6 {
                    let addr = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                    ips.push(IpAddr::V6(Ipv6Addr::from(addr.sin6_addr.s6_addr)));
                }
            }
            atual = ifa.ifa_next;
        }
        libc::freeifaddrs(lista);
    }
    ips
}
