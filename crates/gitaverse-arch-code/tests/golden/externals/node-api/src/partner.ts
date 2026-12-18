const PARTNER_API = 'https://api.parcel-partner.io/shipments';
const DOCS = 'https://docs.parcel-partner.io/v2/shipments';
const SCHEMA = 'http://json-schema.org/draft-07/schema#';
const SAMPLE = 'https://example.com/api/orders';
const LOCAL = 'http://127.0.0.1:8080/v1/health';
const HOME = 'https://www.parcel-partner.io/about';
const TOKEN = 'placeholder-value';

export async function ship(order: string) {
  const res = await fetch(`${PARTNER_API}/${order}`, {
    headers: { authorization: TOKEN },
  });
  return res.json();
}

export const links = [DOCS, SCHEMA, SAMPLE, LOCAL, HOME];
