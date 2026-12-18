const sendgrid = require('@sendgrid/mail');

sendgrid.setApiKey(process.env.SENDGRID_API_KEY);

export function receipt(to: string) {
  return sendgrid.send({ to, from: 'shop@example.com', subject: 'Receipt', text: 'Thanks' });
}
