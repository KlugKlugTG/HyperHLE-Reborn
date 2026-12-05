precision highp int;
#ifdef GL_ES
precision highp float;
#endif

varying vec2 v_texcoord;

uniform sampler2D ig_texture_bind;
uniform vec4 ig_color_value;

void main()
{
	gl_FragColor = texture2D(ig_texture_bind, v_texcoord) * ig_color_value;
}