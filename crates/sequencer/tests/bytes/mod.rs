fn checksum(parts: &[&[u8]]) -> [u8; 4] {
    crc32fast::hash(&parts.concat()).to_be_bytes()
}

fn sealed(checked: Vec<u8>) -> Vec<u8> {
    let trailer = checksum(&[&checked]);
    [&checked[..], &trailer].concat()
}

fn entry(time: u64, bytes: &[u8]) -> Vec<u8> {
    let length = bytes.len() as u32;
    [&time.to_be_bytes()[..], &length.to_be_bytes(), bytes].concat()
}

fn one_file_header(day: u32, rules: u32) -> Vec<u8> {
    sealed(
        [
            &b"OBELLLOG"[..],
            &[0, 1],
            &day.to_be_bytes(),
            &rules.to_be_bytes(),
        ]
        .concat(),
    )
}

fn one_batch(file: &[u8], first: u64, count: u32, body: &[u8]) -> Vec<u8> {
    let checked = [
        &b"BTCH"[..],
        &(body.len() as u32).to_be_bytes(),
        &first.to_be_bytes(),
        &count.to_be_bytes(),
        &checksum(&[body]),
    ]
    .concat();
    let offset = (file.len() as u64).to_be_bytes();
    let header = checksum(&[&file[..22], &offset, &checked]);
    [&checked[..], &header, body].concat()
}

pub(crate) fn one_log(day: u32, rules: u32, batches: &[Vec<(u64, Vec<u8>)>]) -> Vec<u8> {
    let mut bytes = one_file_header(day, rules);
    let mut number = 1;
    for batch in batches {
        let body: Vec<u8> = batch
            .iter()
            .flat_map(|(time, payload)| entry(*time, payload))
            .collect();
        let block = one_batch(&bytes, number, batch.len() as u32, &body);
        bytes.extend(block);
        number += batch.len() as u64;
    }
    bytes
}
